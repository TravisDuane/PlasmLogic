//! Side panels, toolbar and status bar.

use super::{theme, Anchor, App, JogStep, SideTab, Tool};
use crate::machine::{fmt_dur, Cmd, Link, RunState};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Vec2};
use mp_core::config::{LayerUse, LeadKind, OutputMode};

/// One button of a `button_group`.
pub(super) struct GroupItem {
    pub text: String,
    pub tip: String,
    pub enabled: bool,
    /// Shown pressed (an output that is on).
    pub on: bool,
    pub color: Option<Color32>,
}

/// A titled group of buttons: small and wrapped (list), or large squares
/// like the jog buttons. Returns the one clicked.
pub(super) fn button_group(ui: &mut egui::Ui, title: &str, big: bool, items: &[GroupItem]) -> Option<usize> {
    let mut hit = None;
    ui.label(RichText::new(title).small().color(theme::MUTED()));
    if big {
        // Large squares in rows of as many as fit the column, so they run
        // downwards instead of off the side.
        const SIDE: f32 = 62.0;
        const GAP: f32 = 6.0;
        // The width actually seen: a column can be wider than what shows.
        let avail = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left() - 4.0).max(SIDE);
        let per_row = (((avail + GAP) / (SIDE + GAP)).floor() as usize).max(1);
        // Each square goes in its own fixed cell, so rows always line up (a
        // name that wraps can't push its square down).
        for (row, chunk) in items.chunks(per_row).enumerate() {
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(avail, SIDE), Sense::hover());
            {
                for (k, it) in chunk.iter().enumerate() {
                    let cell = egui::Rect::from_min_size(row_rect.min + Vec2::new(k as f32 * (SIDE + GAP), 0.0), Vec2::splat(SIDE));
                    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(cell).layout(egui::Layout::top_down(egui::Align::Min)));
                    let ui = &mut ui;
                    ui.spacing_mut().button_padding = Vec2::splat(4.0);
                    let i = row * per_row + k;
                    let col = if it.on { it.color.unwrap_or(theme::TEXT()) } else { theme::TEXT() };
                    let fill = if it.on { it.color.unwrap_or(theme::ACCENT()).gamma_multiply(0.35) } else { theme::CARD_HI() };
                    // Long names wrap, three lines at most, then end in "..."
                    // (the tip has them whole): every square the same size.
                    let mut job = egui::text::LayoutJob::single_section(it.text.clone(), egui::TextFormat { font_id: FontId::proportional(12.5), color: col, ..Default::default() });
                    job.wrap = egui::text::TextWrapping { max_width: SIDE - 2.0 * ui.spacing().button_padding.x - 4.0, max_rows: 3, break_anywhere: false, overflow_character: Some('\u{2026}') };
                    // Laid out here so the button keeps the 3-line limit (it re-wraps plain text).
                    let b = egui::Button::new(ui.painter().layout_job(job)).fill(fill).corner_radius(egui::CornerRadius::same(8));
                    let r = ui.add_enabled_ui(it.enabled, |ui| ui.add_sized([SIDE, SIDE], b)).inner;
                    if r.on_hover_text(format!("{}\n{}", it.text, it.tip)).clicked() {
                        hit = Some(i);
                    }
                }
            }
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        return hit;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for (i, it) in items.iter().enumerate() {
            let col = if it.on { it.color.unwrap_or(theme::TEXT()) } else { theme::TEXT() };
            // Framed buttons; one that is on is lit.
            let fill = if it.on { it.color.unwrap_or(theme::ACCENT()).gamma_multiply(0.35) } else { theme::CARD_HI() };
            let r = ui.add_enabled(it.enabled, egui::Button::new(RichText::new(&it.text).color(col)).fill(fill));
            if r.on_hover_text(format!("{}\n{}", it.text, it.tip)).clicked() {
                hit = Some(i);
            }
        }
    });
    hit
}

fn output_mode_name(m: OutputMode) -> &'static str {
    match m {
        OutputMode::PlasmaOnOff => "plasma",
        OutputMode::DuringWork => "during work",
        OutputMode::Marker => "scriber",
        OutputMode::Pen => "marker",
        OutputMode::Manual => "manual",
        OutputMode::Air => "air",
        OutputMode::Unused => "unused",
    }
}

fn axes() -> [(&'static str, Color32); 3] {
    [("X", theme::AXIS_X()), ("Y", theme::AXIS_Y()), ("Z", theme::AXIS_Z())]
}

fn num(ui: &mut egui::Ui, v: &mut f64, speed: f64, suffix: &str, decimals: usize) -> bool {
    ui.add(egui::DragValue::new(v).speed(speed).suffix(suffix).max_decimals(decimals).range(0.0..=f64::MAX))
        .changed()
}

/// `num` at a fixed width, so the value's length never widens its panel.
fn num_w(ui: &mut egui::Ui, w: f32, v: &mut f64, speed: f64, suffix: &str, decimals: usize) -> bool {
    let h = ui.spacing().interact_size.y;
    ui.add_sized([w, h], egui::DragValue::new(v).speed(speed).suffix(suffix).max_decimals(decimals).range(0.0..=f64::MAX))
        .changed()
}

impl App {
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // "PlasmLogic": one word, "Logic" in the text colour.
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("Plasm").font(theme::bold(19.0)).color(theme::ACCENT()));
                ui.label(RichText::new("Logic").font(theme::bold(19.0)).color(theme::TEXT()));
            });
            ui.add_space(18.0);
            if ui.add_enabled(!self.busy(), egui::Button::new(super::i18n::t("Open"))).clicked() {
                self.open_dialog();
            }
            ui.add_enabled_ui(!self.busy(), |ui| {
                ui.menu_button(super::i18n::t("Workspace"), |ui| {
                    if ui.button(super::i18n::t("Save workspace…")).on_hover_text("Save the parts on the sheet, where they are, groups, pierce points, ignored paths and the cut settings").clicked() {
                        self.save_workspace_dialog();
                        ui.close();
                    }
                    if ui.button(super::i18n::t("Open workspace…")).on_hover_text("Replace the sheet with a saved workspace (Ctrl+Z brings the old one back)").clicked() {
                        self.open_workspace_dialog();
                        ui.close();
                    }
                    ui.label(RichText::new("Last job reloads on start-up.").small().color(theme::MUTED()));
                });
            });
            if ui.button(super::i18n::t("Settings")).clicked() {
                self.open_settings();
            }
            if self.cfg.camera.enabled {
                ui.toggle_value(&mut self.cam.open, super::i18n::t("Camera")).on_hover_text("Top-down camera picture with the crosshair");
            }
            ui.toggle_value(&mut self.show_log, super::i18n::t("Log"));
            ui.add_space(18.0);

            let (txt, col) = match &self.st.link {
                Link::Connected { firmware } => (format!("USB  ·  MyPlasm CNC  ·  fw {firmware}"), theme::OK()),
                Link::Offline => ("Not connected  ·  simulation".to_string(), theme::WARN()),
                Link::Error(e) if e.contains("in use") => ("Controller in use by MyPlasmCNC.exe  ·  simulation".to_string(), theme::DANGER()),
                Link::Error(_) => ("USB device not found  ·  simulation".to_string(), theme::DANGER()),
            };
            egui::Frame::new()
                .fill(col.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0, col.gamma_multiply(0.7)))
                .corner_radius(egui::CornerRadius::same(13))
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        theme::lamp(ui, true, col, &txt);
                    })
                })
                .response
                .on_hover_text(match &self.st.link {
                    Link::Error(e) => e.clone(),
                    _ => "FTDI device \"MyPlasm CNC\" at 921600 baud".into(),
                });
            let connected = matches!(self.st.link, Link::Connected { .. });
            if connected {
                if ui.add_enabled(!self.busy(), egui::Button::new(super::i18n::t("Disconnect"))).clicked() {
                    self.machine.send(Cmd::Disconnect);
                }
            } else if ui.add_enabled(!self.busy(), egui::Button::new(super::i18n::t("Connect"))).clicked() {
                self.machine.send(Cmd::Connect);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::big_button(ui, "■  STOP", theme::DANGER(), true, Vec2::new(120.0, 34.0))
                    .on_hover_text("Stop everything, torch off  (Esc)")
                    .clicked()
                {
                    self.machine.send(Cmd::Stop);
                    self.jog_held = None;
                }
            });
        });
    }

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let st = &self.st;
        ui.horizontal(|ui| {
            let (txt, col) = match &st.link {
                Link::Connected { .. } => ("USB OK", theme::OK()),
                Link::Offline => ("Offline", theme::WARN()),
                Link::Error(e) if e.contains("in use") => ("Controller in use by another program", theme::DANGER()),
                Link::Error(_) => ("USB device not found", theme::DANGER()),
            };
            theme::lamp(ui, true, col, txt);
            let braking = st.diag.is_some_and(|g| g.braking());
            if braking && st.run != RunState::Idle {
                ui.label(RichText::new("controller braking").small().color(theme::WARN()));
            }
            // Idle but the controller still holds its brake: it ignores moves.
            let stuck = braking && st.run == RunState::Idle && !st.braking && !st.estop;
            if stuck {
                ui.label(RichText::new("Controller locked").strong().color(theme::WARN()));
                if ui.button("Unlock").on_hover_text("The controller holds its brake and ignores moves. Unlock tells it to carry on.").clicked() {
                    self.machine.send(Cmd::Unlock);
                }
            }
            if matches!(st.link, Link::Connected { .. }) {
                ui.label(RichText::new(format!("retries {}  queue {}/2400", st.stats.retries, st.queue)).small().color(theme::MUTED()));
            }
            ui.separator();
            theme::lamp(ui, st.torch, theme::TORCH(), "Torch");
            if self.cfg.thc.torch_via_rs485() {
                theme::lamp(ui, st.out1, theme::ACCENT(), "Out 1");
            }
            theme::lamp(ui, st.out2, theme::ACCENT(), "Out 2");
            // Arc voltage, always in sight: the Plasma Interface's reading on
            // the controller, the simulated arc offline.
            let arc = match st.diag {
                Some(g) if self.cfg.thc.interface_enabled && g.rs485_ok() => Some(match g.arc_raw {
                    999 => "over".to_string(),
                    v => format!("{v:>3} V"),
                }),
                Some(_) if self.cfg.thc.interface_enabled => Some("no RS485".to_string()),
                None if self.offline() => Some(match st.thc {
                    Some(v) if v.volts > 0.0 => format!("{:>3.0} V", v.volts),
                    _ => "  0 V".to_string(),
                }),
                _ => None,
            };
            if let Some(a) = arc {
                ui.separator();
                ui.label(RichText::new(format!("ARC {a}")).font(FontId::monospace(14.0)).strong().color(if st.torch { theme::TORCH() } else { theme::TEXT() }))
                    .on_hover_text("Arc voltage at the torch (Plasma Interface, divider and calibration applied). \"over\" = beyond what the interface can read.");
            }
            ui.separator();
            theme::lamp(ui, st.homed, theme::OK(), super::i18n::t("Homed"));
            // Limits reached (not while homing, which runs onto the switches).
            if st.run != RunState::Homing {
                let hard: Vec<&str> = (0..6).filter(|&k| st.limits[k]).map(|k| mp_core::config::LIMIT_ENDS[k]).collect();
                if !hard.is_empty() {
                    ui.label(RichText::new(format!("LIMIT {}", hard.join(" "))).small().strong().color(theme::DANGER()))
                        .on_hover_text("Limit switch closed. Jog off it the other way.");
                }
                if self.cfg.soft_limits {
                    let mut soft = vec![];
                    for (i, (a, n)) in [(&self.cfg.x, "X"), (&self.cfg.y, "Y"), (&self.cfg.z, "Z")].into_iter().enumerate() {
                        let p = st.pos[i];
                        if st.homed_axes[i] && p <= a.soft_min + 0.05 {
                            soft.push(format!("{n}−"));
                        }
                        if st.homed_axes[i] && p >= a.soft_max - 0.05 {
                            soft.push(format!("{n}+"));
                        }
                    }
                    // Z at the top (its home) is where it lives: not worth a warning.
                    soft.retain(|s| s != "Z+");
                    if !soft.is_empty() {
                        ui.label(RichText::new(format!("Soft limit {}", soft.join(" "))).small().strong().color(theme::WARN()))
                            .on_hover_text("At the soft limit (Settings → Machine): jogs stop here.");
                    }
                }
            }
            if self.cfg.gamepad.enabled {
                theme::lamp(ui, self.pad.connected(), theme::OK(), if self.pad.connected() { "Gamepad" } else { "No gamepad" });
            }
            ui.separator();
            let rs = match st.run {
                RunState::Idle => "Idle",
                RunState::Jogging => "Jogging",
                RunState::Running => "Running",
                RunState::Paused => "Paused",
                RunState::Homing => "Homing",
            };
            ui.label(RichText::new(rs).small().strong());
            ui.label(RichText::new(format!("F {:.0} mm/min", st.feed)).small().monospace().color(theme::MUTED()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(l) = st.log.back() {
                    ui.label(RichText::new(l).small().color(theme::MUTED()));
                }
            });
        });
    }

    /// Live inputs/outputs for testing switches and wiring.
    pub(super) fn io_panel(&mut self, ui: &mut egui::Ui) {
        let diag = self.st.diag;
        let busy = self.busy();
        theme::card_fold(ui, "Inputs / outputs", false, |ui| {
            let sim = self.offline();
            match diag {
                None if sim => {
                    ui.label(RichText::new("Simulation: click an input to close / open that switch.").small().color(theme::MUTED()));
                }
                None => {
                    ui.label(RichText::new("Connect the controller to see live inputs.").small().color(theme::MUTED()));
                }
                Some(g) if !g.params_loaded() => {
                    ui.label(RichText::new("Inputs not sampled yet (no parameter set loaded).").small().color(theme::WARN()));
                }
                Some(_) => {}
            }
            egui::Grid::new("io_inputs").num_columns(2).spacing(Vec2::new(14.0, 4.0)).show(ui, |ui| {
                for (i, name) in mp_core::config::INPUT_NAMES.iter().enumerate() {
                    let on = if sim { self.st.sim_inputs & (1 << i) != 0 } else { diag.is_some_and(|g| g.params_loaded() && g.input(i)) };
                    let col = if diag.is_none() && !sim { theme::MUTED() } else if i == 3 || i == 5 { theme::DANGER() } else { theme::OK() };
                    let nc = if self.cfg.io.inputs_nc[i] { " (NC)" } else { "" };
                    let label = format!("{}  {name}{nc}", i + 1);
                    if sim {
                        // A toggle: the switch stays closed until clicked again.
                        let txt = RichText::new(format!("{} {label}", if on { "●" } else { "○" })).small().color(if on { col } else { theme::TEXT() });
                        if ui
                            .add(egui::Button::new(txt).small().frame(on))
                            .on_hover_text(if on { "Closed – click to open the switch" } else { "Click to close this switch (simulation)" })
                            .clicked()
                        {
                            self.machine.send(Cmd::SimInput { n: i, on: !on });
                        }
                    } else {
                        theme::lamp(ui, on, col, &label);
                    }
                    if i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
            ui.add_space(4.0);
            for n in [1u8, 2] {
                ui.horizontal(|ui| {
                    let on = match diag {
                        Some(g) => g.output(n),
                        None => if n == 1 { self.st.out1 } else { self.st.out2 },
                    };
                    let mode = if n == 1 { self.cfg.io.out1 } else { self.cfg.io.out2 };
                    let label = format!("Out{n} · {}", output_mode_name(mode));
                    let col = if n == 1 { theme::TORCH() } else { theme::ACCENT() };
                    theme::lamp(ui, on, col, &label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new(if on { "Switch off" } else { "Switch on" }).small())
                            .on_hover_text("Switch this output now (test)")
                            .clicked()
                        {
                            self.machine.send(Cmd::Output { n, on: !on });
                        }
                    });
                });
            }
            if let Some(g) = diag {
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    if self.cfg.thc.interface_enabled {
                        theme::lamp(ui, g.rs485_ok(), theme::OK(), if g.rs485_ok() { "RS485 OK" } else { "RS485 no reply" });
                        if g.rs485_ok() {
                            // The controller scales the arc value with the
                            // factor PlasmLogic loads (0xCA): torch volts.
                            let arc = match g.arc_raw {
                                999 => "over".to_string(),
                                v => format!("{v} V"),
                            };
                            ui.label(RichText::new(format!("arc {arc}  aux {}", g.aux_raw)).small().monospace().color(theme::MUTED()))
                                .on_hover_text(
                                    "Arc voltage at the torch (from the interface, divider and calibration applied; \"over\" = \
                                     beyond what the interface can read) and the interface's second value (9999 = none)",
                                );
                            theme::lamp(ui, g.plasma_start(), theme::WARN(), "Plasma start");
                            theme::lamp(ui, g.arc_on_rs485(), theme::OK(), "Arc");
                            // 0x800: only while the torch is off; believed to be ohmic contact.
                            theme::lamp(ui, g.arc_ok_rs485(), theme::OK(), "Ohmic");
                        }
                    } else {
                        ui.label(RichText::new("RS485 off").small().color(theme::MUTED()));
                    }
                    ui.separator();
                    let state = if g.braking() {
                        "braking"
                    } else if g.stopped() {
                        "stopped (ready)"
                    } else {
                        "running"
                    };
                    ui.label(RichText::new(format!("controller: {state}")).small().color(theme::MUTED()))
                        .on_hover_text(format!("flags 0x{:08X}", g.flags));
                });
            }
            if self.cfg.expander.enabled {
                ui.add_space(4.0);
                ui.separator();
                super::expander_ui::io_card(self, ui);
            }
        });
    }

    pub(super) fn log_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            for l in &self.st.log {
                ui.label(RichText::new(l).monospace().size(12.0));
            }
        });
    }

    pub(super) fn dro(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        theme::card(ui, "Position  ·  work coordinates", |ui| {
            // Wraps, so a narrow column never pushes the zero buttons out of sight.
            let mut pick = None;
            let mut calib = None;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Head point").small().color(theme::MUTED()));
                for t in Tool::ALL {
                    if !self.tool_enabled(t) {
                        continue;
                    }
                    let o = self.offset_of(t);
                    let unset = t != Tool::Torch && o == [0.0, 0.0];
                    let r = ui.selectable_label(self.tool == t, t.label()).on_hover_text(if unset {
                        "No offset set yet: right-click to calibrate it".to_string()
                    } else {
                        format!("Readout and the zero buttons use this point ({:+.2}, {:+.2} mm from the torch; remembered). Right-click to calibrate.", o[0], o[1])
                    });
                    if r.clicked() {
                        pick = Some(t);
                    }
                    if t != Tool::Torch {
                        r.context_menu(|ui| {
                            if ui.add_enabled(!busy, egui::Button::new(format!("Calibrate the {} offset…", t.label().to_lowercase()))).clicked() {
                                calib = Some(t);
                                ui.close();
                            }
                        });
                    }
                }
            });
            if let Some(t) = pick {
                self.set_head_point(t);
            }
            if let Some(t) = calib {
                self.calib_tool = Some(t);
                self.calib_mark = None;
            }
            let toff = self.tool_offset();
            for (i, (name, col)) in axes().iter().enumerate() {
                let tool_mach = self.st.pos[i] + if i < 2 { toff[i] } else { 0.0 };
                // Shown counting up from the home corner.
                let sg = self.axis_sign(i);
                let work = sg * (tool_mach - self.work_offset[i]);
                let mach_shown = self.mach_shown(i, tool_mach);
                let row = ui.horizontal(|ui| {
                    ui.label(RichText::new(*name).size(26.0).strong().color(*col));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let editing = self.dro_edit.as_ref().is_some_and(|(a, _)| *a == i);
                        if editing {
                            let (_, text) = self.dro_edit.as_mut().unwrap();
                            let r = ui.add(egui::TextEdit::singleline(text).font(FontId::monospace(26.0)).desired_width(150.0));
                            if !r.has_focus() && !r.lost_focus() {
                                r.request_focus();
                            }
                            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                            if r.lost_focus() {
                                if enter && !esc {
                                    match text.trim().replace(',', ".").parse::<f64>() {
                                        Ok(v) => {
                                            let mm = if self.cfg.imperial_display { v * 25.4 } else { v };
                                            self.work_offset[i] = tool_mach - sg * mm;
                                        }
                                        Err(_) => self.toast("Not a number"),
                                    }
                                }
                                self.dro_edit = None;
                            }
                        } else {
                            let r = ui
                                .add(egui::Label::new(RichText::new(format!("{:>9}", self.fmt_len(work))).font(FontId::monospace(30.0)).color(theme::TEXT())).sense(egui::Sense::click()))
                                .on_hover_text(format!("Double-click to type the work {name} here"));
                            if r.double_clicked() && !busy {
                                self.dro_edit = Some((i, self.fmt_len(work).trim().to_string()));
                            }
                        }
                        ui.label(
                            RichText::new(format!("mach {}", self.fmt_len(mach_shown)))
                                .font(FontId::monospace(11.0))
                                .color(theme::MUTED()),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new(RichText::new("0").size(13.0)).min_size(Vec2::new(44.0, 30.0)))
                            .on_hover_text(format!("Set work {name} = 0 here"))
                            .clicked()
                        {
                            self.work_offset[i] = tool_mach;
                        }
                    });
                });
                let r = row.response.interact(egui::Sense::click()).on_hover_text(if i == 2 { "Right-click: go to, probe, set the lowest Z, mm / inch" } else { "Right-click: go to, zero on home, mm / inch" });
                r.context_menu(|ui| {
                    if i == 2 {
                        self.z_menu(ui, busy);
                        ui.separator();
                    }
                    self.dro_menu(ui, busy);
                });
                if i < 2 {
                    ui.add(egui::Separator::default().spacing(2.0));
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                use mp_core::config::Axis;
                let h = self.st.homed_axes;
                ui.label(RichText::new(super::i18n::t("Home")).small().color(theme::MUTED()));
                let all: Vec<Axis> = self.cfg.homing_sequence.iter().copied().filter(|a| *a != Axis::A).collect();
                let xy: Vec<Axis> = all.iter().copied().filter(|a| *a != Axis::Z).collect();
                let order: String = all.iter().map(|a| format!("{a:?}")).collect();
                let buttons: [(&str, Vec<Axis>, bool, String); 5] = [
                    ("Z", vec![Axis::Z], h[2], "Home Z only".into()),
                    ("X", vec![Axis::X], h[0], "Home X only (raise Z first if the torch could hit anything)".into()),
                    ("Y", vec![Axis::Y], h[1], "Home Y only (raise Z first if the torch could hit anything)".into()),
                    ("XY", xy, h[0] && h[1], "Home X and Y".into()),
                    ("All", all, h.iter().all(|&b| b), format!("Home every axis in the order from Settings → Machine ({order})")),
                ];
                for (label, axes, done, tip) in buttons {
                    let text = RichText::new(label).color(if done { theme::OK() } else { theme::TEXT() });
                    let tip = if done { format!("{tip} – already homed") } else { tip };
                    if ui.add_enabled(!busy && !axes.is_empty(), egui::Button::new(text).min_size(Vec2::new(38.0, 24.0))).on_hover_text(tip).clicked() {
                        self.home(&axes);
                    }
                }
            });
            ui.label(RichText::new(format!("units: {}", self.unit())).small().color(theme::MUTED()));

        });
    }

    /// Right-click on any position readout.
    fn dro_menu(&mut self, ui: &mut egui::Ui, busy: bool) {
        if ui.add_enabled(!busy, egui::Button::new("Go to…")).on_hover_text("Type a work X / Y / Z to move the head point to").clicked() {
            let toff = self.tool_offset();
            let f: [String; 3] = std::array::from_fn(|i| {
                let m = self.st.pos[i] + if i < 2 { toff[i] } else { 0.0 };
                self.fmt_len(self.axis_sign(i) * (m - self.work_offset[i])).trim().to_string()
            });
            self.goto_win = Some((f, String::new()));
            ui.close();
        }
        let mut z = self.cfg.zero_xy_on_home;
        if ui.checkbox(&mut z, "Set work X / Y 0 after homing").on_hover_text("Also in Settings → Machine → Homing").changed() {
            self.cfg.zero_xy_on_home = z;
            self.save_cfg();
        }
        if ui.button(if self.cfg.imperial_display { "Show mm" } else { "Show inch" }).clicked() {
            self.cfg.imperial_display = !self.cfg.imperial_display;
            self.save_cfg();
            ui.close();
        }
    }

    /// Go to: work X / Y / Z for the head point.
    pub(super) fn goto_window(&mut self, ctx: &egui::Context) {
        let Some((mut f, mut err)) = self.goto_win.clone() else { return };
        let mut open = true;
        let mut go = false;
        let mut cancel = false;
        let busy = self.busy();
        egui::Window::new("Go to").id(egui::Id::NULL.with("goto_win")).open(&mut open).collapsible(false).resizable(false).default_width(240.0).show(ctx, |ui| {
            ui.label(RichText::new(format!("Work position of the {}, in {}. Empty = stay.", self.tool.label().to_lowercase(), self.unit())).small().color(theme::MUTED()));
            egui::Grid::new("goto_g").num_columns(2).spacing(Vec2::new(10.0, 6.0)).show(ui, |ui| {
                for (i, (n, col)) in axes().iter().enumerate() {
                    ui.label(RichText::new(*n).size(18.0).strong().color(*col));
                    let r = ui.add(egui::TextEdit::singleline(&mut f[i]).font(FontId::monospace(16.0)).desired_width(120.0));
                    if r.lost_focus() && ui.input(|k| k.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                    ui.end_row();
                }
            });
            if !err.is_empty() {
                ui.label(RichText::new(&err).color(theme::DANGER()));
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new(RichText::new("Go").strong()).min_size(Vec2::new(80.0, 28.0))).clicked() {
                    go = true;
                }
                if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(80.0, 28.0))).clicked() {
                    cancel = true;
                }
            });
        });
        if go {
            match self.go_to_work(&f) {
                Ok(()) => cancel = true,
                Err(e) => err = e,
            }
        }
        self.goto_win = if open && !cancel { Some((f, err)) } else { None };
    }

    /// Right-click on the Z readout.
    fn z_menu(&mut self, ui: &mut egui::Ui, busy: bool) {
        let z = self.st.pos[2];
        if ui.add_enabled(!busy, egui::Button::new("Probe")).on_hover_text("Find the plate under the torch: it becomes work Z 0").clicked() {
            self.probe_material();
            ui.close();
        }
        if self.cfg.height_map.enabled && ui.button("Height map…").clicked() {
            self.hmap_open = true;
            ui.close();
        }
        if ui.add_enabled(!busy, egui::Button::new(super::i18n::t("Set work Z 0 here"))).clicked() {
            self.work_offset[2] = z;
            ui.close();
        }
        ui.separator();
        let homed = self.st.homed_axes[2];
        if ui
            .add_enabled(!busy && homed, egui::Button::new(format!("Lowest Z here (top of slats): {}", self.fmt_len(z))))
            .on_hover_text(if self.cfg.sensing.floating_switch {
                "Rest the torch on the slats first. Floating head: leave room below for the float travel (switch correction), or a probe on thin sheet stops here before the switch closes. Jobs, probing and THC never go below this."
            } else {
                "Jog the torch down to just above the slats first. Jobs, probing and THC never go below this."
            })
            .on_disabled_hover_text("Home Z first, so this height means the same next time")
            .clicked()
        {
            self.cfg.z.soft_min = z;
            let _ = self.cfg.save(&self.cfg_path);
            self.machine.send(Cmd::SetConfig(Box::new(self.cfg.clone())));
            self.toast(format!("Lowest Z set to {} (machine)", self.fmt_len(z)));
            ui.close();
        }
        ui.label(RichText::new(format!("now {} · switch is 0", self.fmt_len(self.cfg.z.soft_min))).small().color(theme::MUTED()));
    }

    /// Measure the laser/scribe offset: mark a spot with the torch, then jog
    /// until the tool points at the same spot.
    /// Calibrate a head's offset from the torch, in its own small window:
    /// the torch on a mark, then that head on the same mark.
    pub(super) fn calibrate_window(&mut self, ctx: &egui::Context) {
        let Some(tool) = self.calib_tool else { return };
        let busy = self.busy();
        let name = tool.label().to_lowercase();
        let mut open = true;
        let mut done = None;
        egui::Window::new(format!("Calibrate the {name}"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - Vec2::new(160.0, 120.0))
            .show(ctx, |ui| {
                let o = self.offset_of(tool);
                ui.label(RichText::new(format!("Now {:+.2}, {:+.2} mm from the torch", o[0], o[1])).small().color(theme::MUTED()));
                ui.add_space(4.0);
                match self.calib_mark {
                    None => {
                        ui.label("1. Jog the torch tip over a mark (e.g. a small pierce).");
                        if ui.add_enabled(!busy, egui::Button::new("The torch is on the mark")).clicked() {
                            self.calib_mark = Some([self.st.pos[0], self.st.pos[1]]);
                        }
                    }
                    Some(m) => {
                        ui.label(format!("2. Jog until the {name} points at the same mark."));
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!busy, egui::Button::new(format!("The {name} is on the mark"))).clicked() {
                                done = Some([m[0] - self.st.pos[0], m[1] - self.st.pos[1]]);
                            }
                            if ui.button("Back").clicked() {
                                self.calib_mark = None;
                            }
                        });
                    }
                }
            });
        if let Some(off) = done {
            match tool {
                Tool::Laser => self.cfg.functions.laser_offset = off,
                Tool::Scribe => self.cfg.functions.scriber_offset = off,
                Tool::Marker => self.cfg.functions.marker_offset = off,
                Tool::Camera => self.cfg.camera.offset = off,
                Tool::Torch => {}
            }
            self.calib_mark = None;
            self.calib_tool = None;
            let _ = self.cfg.save(&self.cfg_path);
            self.machine.send(Cmd::SetConfig(Box::new(self.cfg.clone())));
            self.rebuild_job();
            self.toast(format!("{} offset set to {:+.2}, {:+.2} mm", tool.label(), off[0], off[1]));
        }
        if !open {
            self.calib_tool = None;
            self.calib_mark = None;
        }
    }
    /// Side view of the torch over the plate: live Z, the cut / pierce / travel
    /// heights of the current preset, and the arc while the torch fires.
    pub(super) fn torch_panel(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        let plate = self.work_offset[2];
        // Work Z 0 set some other way since the last probe: draw from it.
        if self.work_offset[2] != self.last_work0 {
            self.plate_from_probe = self.material_z == Some(self.work_offset[2]);
            self.last_work0 = self.work_offset[2];
        }
        let zw = self.st.pos[2] - plate; // torch tip above work Z 0 (the numbers)
        // The picture: the tip above the plate under it. The simulator knows
        // that exactly; on the machine it is the last probe (moved by the
        // height map while a job follows it), else work Z 0.
        let job_on = self.run_is_job && matches!(self.st.run, RunState::Running | RunState::Paused);
        let plate_m = match self.st.thc {
            Some(t) if self.offline() && t.plate_z.is_finite() => t.plate_z,
            _ => match self.material_z.filter(|_| self.plate_from_probe) {
                Some(m) => {
                    let follow = job_on && self.cfg.height_map.enabled && self.cfg.height_map.follow && !self.cfg.thc.active();
                    match (&self.hmap, self.st.probe_pts.last()) {
                        (Some(h), Some(l)) if follow => m + h.at(self.st.pos[0], self.st.pos[1]) - h.at(l[0], l[1]),
                        _ => m,
                    }
                }
                None => plate,
            },
        };
        // Touching (the probe input closed): the material is where the tip is.
        // Probing alone is not touching: on the way down the torch is in the air.
        let raw = self.st.pos[2] - plate_m;
        let detect = self.st.diag.is_some_and(|g| g.input(self.cfg.sensing.probe_input) || g.input(crate::homing::IN_OHMIC))
            || self.st.sim_inputs & (1 << self.cfg.sensing.probe_input) != 0
            || (self.offline() && self.st.probing && raw <= 0.05);
        let touching = detect;
        // Torch below the known plate without touching it: that plate is
        // wrong (work Z 0 not set yet sits at the top of travel, Z 0). Draw
        // the top of the slats (Lowest Z) instead, never the tip.
        let plate_m = if raw < -0.05 && !touching {
            let slats = self.cfg.z.soft_min;
            if self.st.pos[2] > slats + 0.05 { slats } else { self.st.pos[2] - 3.0 }
        } else {
            plate_m
        };
        let z = self.st.pos[2] - plate_m;
        let firing = self.arc_lit();
        let p = self.params.clone();
        let p = &p;
        let marks = [
            ("travel", p.floating_height, theme::MUTED()),
            ("pierce", p.pierce_height, theme::WARN()),
            ("cut", p.cut_height, theme::OK()),
        ];
        let show_view = self.cfg.ui.shown("torch.view");
        let (_, bg) = theme::card_bg(ui, "torch", "Torch height", |ui| {
            if show_view {
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 116.0), Sense::hover());
            let painter = ui.painter_at(rect);
            // Vertical scale, not to scale: the plate and the cut / pierce /
            // travel heights sit at fixed, evenly spaced lines (a tall travel
            // height no longer squeezes cut and pierce together), and Z is
            // placed between them in proportion.
            let knots = height_knots(&[p.cut_height, p.pierce_height, p.floating_height], z);
            let top_mm = knots.last().map_or(20.0, |k| k.0);
            let y_of = |mm: f64| -> f32 { rect.bottom() - knot_frac(&knots, mm) * rect.height() };
            painter.rect_filled(rect, 6.0, theme::BG());
            let tx = rect.left() + w * 0.42; // torch centre
            // Plate. Simulation with an uneven plate: its profile along X
            // around the torch (0.4 mm per pixel), sliding by as X moves.
            let uneven = self.offline() && self.sim_plate;
            // Eased XY: the position readout steps once per controller poll,
            // so follow it with a short exponential lag (constant speed in →
            // constant speed out) and slide the plate along the direction of
            // travel, not just X.
            let now = ui.input(|i| i.time);
            let dt = (now - self.anim_t).clamp(0.0, 0.1);
            self.anim_t = now;
            let target = [self.st.pos[0], self.st.pos[1]];
            let xy = self.anim_xy.get_or_insert(target);
            if (target[0] - xy[0]).hypot(target[1] - xy[1]) > 50.0 {
                *xy = target; // a jump (homing, set position): don't animate it
            }
            let k = 1.0 - (-dt * 12.0).exp();
            let step = [(target[0] - xy[0]) * k, (target[1] - xy[1]) * k];
            xy[0] += step[0];
            xy[1] += step[1];
            let xy = *xy;
            let v = step[0].hypot(step[1]);
            if v > 1e-6 {
                let d = [step[0] / v, step[1] / v];
                let a = 1.0 - (-dt * 4.0).exp();
                let nd = [self.anim_dir[0] + (d[0] - self.anim_dir[0]) * a, self.anim_dir[1] + (d[1] - self.anim_dir[1]) * a];
                let n = nd[0].hypot(nd[1]);
                if n > 1e-6 {
                    self.anim_dir = [nd[0] / n, nd[1] / n];
                }
            }
            if (target[0] - xy[0]).hypot(target[1] - xy[1]) > 0.005 {
                ui.ctx().request_repaint();
            }
            let dir = self.anim_dir;
            // Touching or probing below the old work Z 0: the material is
            // where the tip is (it can't be inside it), so the plate is
            // drawn there and the torch sits on top.
            // The tip can't be inside the material: if it reads lower, the
            // material is lower than known (probing down to it).
            let plate_mm = if touching { z.min(0.0) } else { 0.0 };
            let py = if uneven {
                let surf = |px: f32| {
                    let s = (px - tx) as f64 * 0.4;
                    y_of(plate_mm + crate::thc::plate_dz(xy[0] + dir[0] * s, xy[1] + dir[1] * s) - crate::thc::plate_dz(xy[0], xy[1]))
                };
                let mut px = rect.left();
                while px < rect.right() {
                    let nx = (px + 3.0).min(rect.right());
                    let (a, b) = (surf(px), surf(nx));
                    painter.add(egui::Shape::convex_polygon(
                        vec![egui::pos2(px, a), egui::pos2(nx, b), egui::pos2(nx, rect.bottom()), egui::pos2(px, rect.bottom())],
                        Color32::from_rgb(0x4a, 0x50, 0x58),
                        Stroke::NONE,
                    ));
                    painter.line_segment([egui::pos2(px, a), egui::pos2(nx, b)], Stroke::new(1.5, Color32::from_rgb(0x8a, 0x92, 0x9c)));
                    px = nx;
                }
                painter.text(egui::pos2(rect.left() + 6.0, rect.bottom() - 3.0), Align2::LEFT_BOTTOM, "uneven plate (sim)", FontId::proportional(10.5), theme::TEXT());
                surf(tx)
            } else {
                let py = y_of(plate_mm);
                let plate_rect = egui::Rect::from_min_max(egui::pos2(rect.left(), py), rect.right_bottom());
                painter.rect_filled(plate_rect, 0.0, Color32::from_rgb(0x4a, 0x50, 0x58));
                painter.line_segment([egui::pos2(rect.left(), py), egui::pos2(rect.right(), py)], Stroke::new(1.5, Color32::from_rgb(0x8a, 0x92, 0x9c)));
                let label = if (self.st.probing || detect) && z <= 0.05 { "material (touching)" } else { "plate" };
                painter.text(egui::pos2(rect.left() + 6.0, py + 3.0), Align2::LEFT_TOP, label, FontId::proportional(10.5), theme::TEXT());
                py
            };
            // Reference heights.
            for (name, mm, col) in marks {
                let y = y_of(mm);
                let mut x = rect.left() + 4.0;
                while x < rect.right() - 70.0 {
                    painter.line_segment([egui::pos2(x, y), egui::pos2((x + 6.0).min(rect.right() - 70.0), y)], Stroke::new(1.0, col.gamma_multiply(0.7)));
                    x += 10.0;
                }
                painter.text(egui::pos2(rect.right() - 4.0, y), Align2::RIGHT_CENTER, format!("{name} {mm:.1}"), FontId::proportional(10.5), col);
            }
            // Torch: body + nozzle, tip at Z (clamped to the view, arrow if off-scale).
            let sense = &self.cfg.sensing;
            let tip_raw = y_of(z);
            let tip_y = tip_raw;
            let body_w = 22.0;
            let nozzle_h = 12.0;
            let body = egui::Rect::from_min_max(egui::pos2(tx - body_w / 2.0, rect.top() - 4.0), egui::pos2(tx + body_w / 2.0, tip_y - nozzle_h));
            if body.height() > 0.0 {
                painter.rect_filled(body, 3.0, Color32::from_rgb(0x9a, 0xa3, 0xad));
                painter.rect_filled(egui::Rect::from_min_max(egui::pos2(body.left(), body.bottom() - 8.0), body.right_bottom()), 0.0, Color32::from_rgb(0x6b, 0x72, 0x7a));
            }
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(tx - body_w / 2.0, tip_y - nozzle_h),
                    egui::pos2(tx + body_w / 2.0, tip_y - nozzle_h),
                    egui::pos2(tx + 4.0, tip_y),
                    egui::pos2(tx - 4.0, tip_y),
                ],
                Color32::from_rgb(0xc8, 0x8a, 0x3a),
                Stroke::NONE,
            ));
            if z > top_mm {
                painter.text(egui::pos2(tx + body_w, rect.top() + 4.0), Align2::LEFT_TOP, "▲ above view", FontId::proportional(10.5), theme::MUTED());
            }
            // Height sensing: the ohmic contact on the nozzle.
            if sense.ohmic && (self.st.probing || detect) {
                let teal = Color32::from_rgb(0x38, 0xd5, 0xf0);
                // Sensing voltage on the nozzle while probing.
                painter.line_segment([egui::pos2(tx - 4.0, tip_y), egui::pos2(tx + 4.0, tip_y)], Stroke::new(2.0, teal));
                if detect {
                    let t = now as f32;
                    let r = 6.0 + 2.0 * (t * 20.0).sin().abs();
                    painter.circle_filled(egui::pos2(tx, py), r, teal.gamma_multiply(0.35));
                    for k in 0..6 {
                        let a = k as f32 * std::f32::consts::TAU / 6.0 + t * 3.0;
                        let d = Vec2::new(a.cos(), a.sin().abs() * -0.6);
                        painter.line_segment([egui::pos2(tx, py) + d * 3.0, egui::pos2(tx, py) + d * 10.0], Stroke::new(1.2, teal));
                    }
                    painter.text(egui::pos2(tx - body_w, py - 4.0), Align2::RIGHT_BOTTOM, "ohmic contact", FontId::proportional(10.0), teal);
                    ui.ctx().request_repaint();
                } else {
                    painter.text(egui::pos2(tx - body_w, tip_y), Align2::RIGHT_CENTER, "ohmic", FontId::proportional(10.0), teal.gamma_multiply(0.8));
                }
            }
            if self.st.probing {
                painter.text(egui::pos2(rect.left() + 6.0, rect.top() + 4.0), Align2::LEFT_TOP, "PROBING", FontId::proportional(12.0), theme::ACCENT());
                ui.ctx().request_repaint();
            }
            // Arc: a short flickering cone below the nozzle (about 10 mm on
            // the view's scale). Sparks only where it reaches the plate.
            if firing {
                let t = now as f32;
                let arc_end = y_of((z - 10.0).max(plate_mm)).min(py);
                let touching = arc_end >= py - 0.5;
                let gap = (arc_end - tip_y).max(2.0);
                let flick = 1.0 + 0.08 * (t * 11.0).sin() + 0.05 * (t * 17.3 + 1.3).sin() + 0.04 * (t * 29.7 + 2.1).sin();
                for (wid, col) in [(7.0 * flick, Color32::from_rgba_unmultiplied(255, 140, 26, 90)), (4.0 * flick, Color32::from_rgba_unmultiplied(255, 200, 80, 200)), (1.6, Color32::from_rgb(255, 250, 230))] {
                    painter.add(egui::Shape::convex_polygon(
                        vec![egui::pos2(tx - 3.0, tip_y), egui::pos2(tx + 3.0, tip_y), egui::pos2(tx + wid, tip_y + gap), egui::pos2(tx - wid, tip_y + gap)],
                        col,
                        Stroke::NONE,
                    ));
                }
                if touching {
                    painter.circle_filled(egui::pos2(tx, py), 10.0 * flick, Color32::from_rgba_unmultiplied(255, 150, 40, 70));
                    painter.circle_filled(egui::pos2(tx, py), 3.5, Color32::from_rgb(255, 245, 210));
                    // Sparks: most blown down through the cut, some splashing
                    // up off the plate and falling back; thrown back against
                    // the direction of travel. Each on its own cycle.
                    const N: usize = 60;
                    let back = if dir[0] >= 0.0 { -1.0 } else { 1.0 };
                    let rnd = |a: f32, b: f32| {
                        let s = (a * 12.989 + b * 78.233).sin() * 43758.5;
                        s - s.floor()
                    };
                    for k in 0..N {
                        let kf = k as f32;
                        let cyc = t * (3.5 + (k % 7) as f32 * 0.4) + kf / N as f32;
                        let (r, r2, r3) = (rnd(cyc.floor(), kf), rnd(cyc.floor() + 7.1, kf), rnd(cyc.floor() + 3.3, kf));
                        let up = r3 < 0.35;
                        let speed = 18.0 + 30.0 * r2;
                        let pos = |ph: f32| {
                            let dx = (back * (0.2 + 0.8 * r) + (r2 - 0.5) * 0.8) * speed * ph;
                            let dy = if up {
                                // Up off the plate, then back down.
                                -(10.0 + 14.0 * r) * ph + 26.0 * ph * ph
                            } else {
                                2.0 + speed * 0.8 * ph + 10.0 * ph * ph
                            };
                            egui::pos2(tx + dx, py + dy)
                        };
                        let ph = cyc.fract();
                        let a = pos((ph - 0.09).max(0.0));
                        let b = pos(ph);
                        let hot = r3 > 0.8;
                        let col = if hot { Color32::from_rgb(255, 250, 220) } else if r > 0.5 { Color32::from_rgb(255, 200, 90) } else { Color32::from_rgb(255, 140, 40) };
                        let fade = (1.0 - ph).powf(1.5);
                        painter.line_segment([a, b], Stroke::new(if hot { 1.4 } else { 1.0 }, col.gamma_multiply(fade)));
                    }
                }
                painter.text(egui::pos2(rect.left() + 6.0, rect.top() + 4.0), Align2::LEFT_TOP, "ARC ON", FontId::proportional(12.0), theme::TORCH());
                ui.ctx().request_repaint();
            }
            resp.on_hover_text("Side view: torch tip above the plate under it (the last probe, or work Z 0). Dashed lines = heights of the current preset. Not to scale: the heights are evenly spaced so cut and pierce stay readable.");
            }

            // Numbers.
            let z = zw;
            let state = if self.st.torch && !firing {
                "torch on – no arc"
            } else if firing {
                if (z - p.pierce_height).abs() < 0.3 { "piercing" } else { "cutting" }
            } else if (z - p.floating_height).abs() < 0.3 {
                "at travel height"
            } else if z < 0.0 {
                "below work Z 0!"
            } else {
                "torch off"
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Z {}", self.fmt_len(z))).font(FontId::monospace(16.0)).color(theme::AXIS_Z()))
                    .on_hover_text(format!("Torch tip above work Z 0 · machine Z {}", self.fmt_len(self.st.pos[2])));
                ui.label(RichText::new(state).small().color(if firing { theme::TORCH() } else { theme::MUTED() }));
            });
            ui.horizontal(|ui| {
                let (text, tip) = match self.material_z {
                    Some(m) => (
                        format!("Material Z {}", self.fmt_len(m)),
                        format!(
                            "Machine Z of the material top, found by the last probe. The torch is {} above it.",
                            self.fmt_len(self.st.pos[2] - m)
                        ),
                    ),
                    None => ("Material Z  –".to_string(), "Not probed yet: press Probe (or a job with material detect probes it)".to_string()),
                };
                ui.label(RichText::new(text).font(FontId::monospace(14.0)).color(theme::TEXT())).on_hover_text(tip);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let how = if self.cfg.sensing.floating_switch { "floating head" } else { "ohmic" };
                    if ui
                        .add_enabled(!busy, egui::Button::new("Probe"))
                        .on_hover_text(format!(
                            "Find the material under the torch ({how}): Z goes down slowly from here (up to {:.0} mm), \
                             the top becomes Material Z and work Z 0, then Z goes to travel height. \
                             Jog the torch over the material and fairly close to it first.",
                            self.cfg.sensing.detection_height + 25.0
                        ))
                        .clicked()
                    {
                        self.probe_material();
                    }
                    let tip = match &self.hmap {
                        Some(m) if self.cfg.height_map.follow => format!("Height map: on, spread {} {}", self.fmt_len(m.max() - m.min()), self.unit()),
                        Some(_) => "Height map: made, not followed".to_string(),
                        None => "Height map: touch off on a grid, and the torch follows the plate while cutting".to_string(),
                    };
                    if self.cfg.height_map.enabled && ui.selectable_label(self.hmap_open, "Map").on_hover_text(tip).clicked() {
                        self.hmap_open = !self.hmap_open;
                    }
                });
            });
        });
        let _ = plate;
        bg.context_menu(|ui| self.view_menu(ui, &[("torch.view", "Side view picture")], &[]));
    }

    /// Right-click menu of a card: show / hide its parts and pick list or
    /// large buttons. Saved with the machine settings.
    pub(super) fn view_menu(&mut self, ui: &mut egui::Ui, shows: &[(&str, &str)], bigs: &[(&str, &str)]) {
        use mp_core::config::UiPrefs;
        let mut changed = false;
        if !shows.is_empty() {
            ui.label(RichText::new("Show").small().color(theme::MUTED()));
            for (key, label) in shows {
                let mut on = self.cfg.ui.shown(key);
                if ui.checkbox(&mut on, *label).changed() {
                    UiPrefs::set(&mut self.cfg.ui.hidden, key, !on);
                    changed = true;
                }
            }
        }
        if !bigs.is_empty() {
            ui.separator();
            ui.label(RichText::new("Buttons").small().color(theme::MUTED()));
            for (key, label) in bigs {
                let big = self.cfg.ui.is_big(key);
                ui.horizontal(|ui| {
                    ui.label(*label);
                    if ui.selectable_label(!big, "List").clicked() {
                        UiPrefs::set(&mut self.cfg.ui.big, key, false);
                        changed = true;
                    }
                    if ui.selectable_label(big, "Large").clicked() {
                        UiPrefs::set(&mut self.cfg.ui.big, key, true);
                        changed = true;
                    }
                });
            }
        }
        if changed {
            self.save_cfg();
        }
    }

    /// THC, park / F-keys, outputs and macros, moved out of the jog and
    /// torch cards. Right-click it to pick what shows and how.
    pub(super) fn tools_panel(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy();
        let ui_prefs = self.cfg.ui.clone();
        let (_, bg) = theme::card_bg(ui, "tools", "Tools", |ui| {
            let mut any = false;
            if ui_prefs.shown("tools.thc") {
                any = true;
                self.thc_section(ui);
                if self.offline()
                    && self.st.torch
                    && matches!(self.st.run, crate::machine::RunState::Running | crate::machine::RunState::Idle)
                    && ui
                        .button(RichText::new("Lose the arc (test)").small().color(theme::WARN()))
                        .on_hover_text("Simulation: the arc goes out now, as if the tip blew or the ground came off. Shows what ARC auto restart (Settings → Electronics) does.")
                        .clicked()
                {
                    self.machine.send(Cmd::SimArcLoss);
                }
            }
            // F-keys that are set up (Settings → F-keys).
            let keys: Vec<(usize, String, String)> = (0..12).filter_map(|n| self.fkey_label(n).map(|(l, t)| (n, l, t))).collect();
            if ui_prefs.shown("tools.fkeys") && !keys.is_empty() {
                any = true;
                ui.add_space(4.0);
                let items: Vec<GroupItem> = keys
                    .iter()
                    .map(|(n, l, t)| GroupItem { text: format!("F{} {l}", n + 1), tip: format!("{t}  ·  key F{}", n + 1), enabled: !busy, on: self.flashing(&format!("fkey{n}")), color: None })
                    .collect();
                if let Some(k) = button_group(ui, "Park / F-keys", ui_prefs.is_big("tools.fkeys"), &items) {
                    self.run_fkey(keys[k].0);
                }
            }
            if ui_prefs.shown("tools.outputs") {
                any = true;
                ui.add_space(4.0);
                let rs485 = self.cfg.thc.torch_via_rs485();
                let mut items = vec![GroupItem {
                    text: "Torch".into(),
                    tip: if rs485 { "Fires the plasma torch (Plasma Interface)!".into() } else { "OUT1 – fires the plasma torch!".into() },
                    enabled: !busy,
                    on: self.st.torch,
                    color: Some(theme::TORCH()),
                }];
                let mut outs = vec![crate::machine::TORCH];
                // With the Plasma Interface firing the torch, OUT1 is free.
                if rs485 {
                    items.push(GroupItem { text: "OUT1".into(), tip: "Switch OUT1".into(), enabled: !busy, on: self.st.out1, color: None });
                    outs.push(1);
                }
                items.push(GroupItem { text: "OUT2".into(), tip: "Switch OUT2".into(), enabled: !busy, on: self.st.out2, color: None });
                outs.push(2);
                if let Some(k) = button_group(ui, "Outputs", ui_prefs.is_big("tools.outputs"), &items) {
                    self.machine.send(Cmd::Output { n: outs[k], on: !items[k].on });
                }
            }
            if ui_prefs.shown("tools.macros") && !self.cfg.macros.is_empty() {
                any = true;
                ui.add_space(4.0);
                let items: Vec<GroupItem> = self
                    .cfg
                    .macros
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        let steps: Vec<&str> = m.steps.iter().map(|s| mp_core::config::MacroStep::KINDS[s.kind()]).collect();
                        GroupItem {
                            text: m.name.clone(),
                            tip: format!("Run: {} (edit in Settings → I/O & macros)", steps.join(", ")),
                            enabled: !busy && !m.steps.is_empty(),
                            on: self.flashing(&format!("macro{i}")),
                            color: None,
                        }
                    })
                    .collect();
                if let Some(i) = button_group(ui, "Macros", ui_prefs.is_big("tools.macros"), &items) {
                    self.run_macro(i);
                }
            }
            if !any {
                ui.label(RichText::new("Everything is hidden – right-click here to show parts again").small().color(theme::MUTED()));
            }
        });
        bg.context_menu(|ui| {
            self.view_menu(
                ui,
                &[("tools.thc", "Height control (THC)"), ("tools.fkeys", "Park / F-keys"), ("tools.outputs", "Outputs"), ("tools.macros", "Macros")],
                &[("tools.fkeys", "Park / F-keys"), ("tools.outputs", "Outputs"), ("tools.macros", "Macros")],
            );
        });
    }

    /// A jog button shown pressed: held now (keys, gamepad, mouse) or a
    /// step just taken that way.
    fn jog_lit(&self, dir: [i8; 3]) -> bool {
        let held = self.jog_held.is_some_and(|h| {
            if dir.iter().filter(|&&d| d != 0).count() > 1 {
                h == dir
            } else {
                (0..3).all(|i| dir[i] == 0 || h[i] == dir[i]) && (0..3).any(|i| dir[i] != 0)
            }
        });
        held || self.flashing(&format!("jog{dir:?}"))
    }

    pub(super) fn jog_panel(&mut self, ui: &mut egui::Ui) {        let busy = self.busy();
        let (_, bg) = theme::card_bg(ui, "jog", "Jog", |ui| {
            let size = 58.0;
            let mut held: Option<[i8; 3]> = None;
            let mut clicked: Option<[i8; 3]> = None;
            let mut torch_click = false;
            let torch_mid = self.cfg.ui.is_big("jog.torch");
            ui.horizontal(|ui| {
                egui::Grid::new("jog_xy").spacing(Vec2::splat(6.0)).show(ui, |ui| {
                    for row in [1i8, 0, -1] {
                        for col in [-1i8, 0, 1] {
                            if row == 0 && col == 0 {
                                if torch_mid {
                                    let on = self.st.torch;
                                    let b = egui::Button::new(RichText::new("Torch").size(13.0).strong().color(if on { Color32::BLACK } else { theme::TORCH() }))
                                        .fill(if on { theme::TORCH() } else { theme::CARD() })
                                        .stroke(Stroke::new(1.5, theme::TORCH()))
                                        .min_size(Vec2::splat(size));
                                    let tip = if self.cfg.thc.torch_via_rs485() { "Fires the plasma torch (Plasma Interface)!" } else { "OUT1 – fires the plasma torch!" };
                                    if ui.add_enabled(!busy, b).on_hover_text(tip).clicked() {
                                        torch_click = true;
                                    }
                                } else {
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
                                    ui.painter().text(r.center(), Align2::CENTER_CENTER, "XY", FontId::proportional(13.0), theme::MUTED());
                                }
                                continue;
                            }
                            let dir = [col, row, 0];
                            let label = match (col, row) {
                                (1, 0) => "X+",
                                (-1, 0) => "X−",
                                (0, 1) => "Y+",
                                (0, -1) => "Y−",
                                _ => "",
                            };
                            let r = jog_button(ui, size, Vec2::new(col as f32, -row as f32), label, !busy, theme::TEXT());
                            if self.jog_lit(dir) {
                                theme::lit(ui, r.rect);
                            }
                            if r.is_pointer_button_down_on() {
                                held = Some(dir);
                            }
                            if r.clicked() {
                                clicked = Some(dir);
                            }
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (dz, label) in [(1i8, "Z+"), (-1i8, "Z−")] {
                        let nudge = self.job_running() && self.cfg.run_z_step > 0.0;
                        let r = jog_button(ui, size, Vec2::new(0.0, -dz as f32), label, !busy || nudge, theme::AXIS_Z());
                        let r = if nudge { r.on_hover_text(format!("Job running: nudges the torch {} {} a press", self.fmt_len(self.cfg.run_z_step), self.unit())) } else { r };
                        if self.jog_lit([0, 0, dz]) {
                            theme::lit(ui, r.rect);
                        }
                        if r.is_pointer_button_down_on() {
                            held = Some([0, 0, dz]);
                        }
                        if r.clicked() {
                            clicked = Some([0, 0, dz]);
                        }
                    }
                    let (r, _) = ui.allocate_exact_size(Vec2::new(size, size), Sense::hover());
                    let (txt, col) = if self.st.z_nudge.abs() > 1e-9 && self.run_is_job && self.st.run != RunState::Idle {
                        (format!("nudged\n{}", self.fmt_dev(self.st.z_nudge)), theme::ACCENT())
                    } else {
                        ("torch\nheight".to_string(), theme::MUTED())
                    };
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, txt, FontId::proportional(11.0), col);
                });
            });

            if torch_click {
                self.machine.send(Cmd::Output { n: crate::machine::TORCH, on: !self.st.torch });
            }
            match self.jog_step {
                JogStep::Continuous => {
                    if let Some(d) = held {
                        if self.jog_held != Some(d) {
                            self.jog_held = None;
                            self.jog(d, true);
                            self.jog_by_pointer = true;
                            self.key_jog = false;
                        }
                    } else if self.jog_by_pointer {
                        self.jog_by_pointer = false;
                        if let Some(d) = self.jog_held {
                            self.jog(d, false);
                        }
                    }
                }
                JogStep::Step(_) => {
                    if let Some(d) = clicked {
                        self.jog(d, true);
                    }
                }
            }

            if self.wheel.active() {
                ui.label(RichText::new(self.wheel.status()).small().color(theme::ACCENT())).on_hover_text("Jog wheel – beta (Settings → Jog wheel)");
            }
            if !self.cfg.ui.shown("jog.settings") {
                return;
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Step").small().color(theme::MUTED()));
                for (s, label) in [
                    (JogStep::Continuous, "Cont."),
                    (JogStep::Step(0.1), "0.1"),
                    (JogStep::Step(1.0), "1"),
                    (JogStep::Step(10.0), "10"),
                    (JogStep::Step(100.0), "100"),
                ] {
                    if ui.selectable_label(self.jog_step == s, label).clicked() {
                        self.jog_step = s;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Speed").small().color(theme::MUTED()));
                ui.add(egui::Slider::new(&mut self.jog_pct, 1.0..=100.0).suffix(" %").integer());
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Z nudge while cutting").small().color(theme::MUTED())).on_hover_text("While a job runs, Z+ / Z− raise or lower the torch by this much for the rest of the job. 0 = off.");
                let k = if self.cfg.imperial_display { 25.4 } else { 1.0 };
                let mut v = self.cfg.run_z_step / k;
                if ui.add(egui::DragValue::new(&mut v).range(0.0..=2.0 / k).speed(0.01 / k).max_decimals(3).suffix(format!(" {}", self.unit()))).changed() {
                    self.cfg.run_z_step = v * k;
                    self.save_cfg();
                }
            });
            ui.label(
                RichText::new(format!(
                    "XY {:.0} · Z {:.0} mm/min",
                    self.jog_feed(false),
                    self.jog_feed(true)
                ))
                .small()
                .color(theme::MUTED()),
            );

            if self.cfg.safe_speed_until_homed && self.cfg.home_switches && !self.st.homed_axes.iter().all(|&h| h) {
                let axes = [&self.cfg.x, &self.cfg.y, &self.cfg.z];
                let slow: Vec<String> = (0..3).filter(|&i| !self.st.homed_axes[i]).map(|i| format!("{} {:.0}", ["X", "Y", "Z"][i], axes[i].safe_speed)).collect();
                ui.label(RichText::new(format!("Not homed, safety speed: {} mm/min", slow.join(", "))).small().color(theme::WARN()))
                    .on_hover_text("Settings → Machine → Homing → \"Safety speed until homed\"");
            }
        });
        bg.context_menu(|ui| {
            self.view_menu(ui, &[("jog.settings", "Step and speed")], &[]);
            let mut on = self.cfg.ui.is_big("jog.torch");
            if ui.checkbox(&mut on, "Torch button in the middle").changed() {
                mp_core::config::UiPrefs::set(&mut self.cfg.ui.big, "jog.torch", on);
                self.save_cfg();
            }
        });
    }

    pub(super) fn run_panel(&mut self, ui: &mut egui::Ui) {
        let st = self.st.clone();
        let (_, bg) = theme::card_bg(ui, "program", "Program", |ui| {
            let has_job = self.job.is_some();
            let locked = !self.offline() && !self.cfg.allow_hw_motion;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 16.0) / 3.0;
                let sz = Vec2::new(w, 40.0);
                match st.run {
                    RunState::Paused => {
                        let r = theme::big_button(ui, "RESUME", theme::OK(), true, sz);
                        if self.flashing("start") {
                            theme::lit(ui, r.rect);
                        }
                        if r.clicked() {
                            self.resume();
                        }
                    }
                    _ => {
                        let can = has_job && matches!(st.run, RunState::Idle) && !locked;
                        let r = theme::big_button(ui, "START", theme::OK(), can, sz);
                        if self.flashing("start") {
                            theme::lit(ui, r.rect);
                        }
                        if r.clicked() {
                            self.start_job();
                        }
                    }
                }
                let can_pause = matches!(st.run, RunState::Running | RunState::Homing);
                let r = theme::big_button(ui, "PAUSE", theme::WARN(), can_pause, sz).on_hover_text("Space");
                if self.flashing("pause") {
                    theme::lit(ui, r.rect);
                }
                if r.clicked() {
                    self.machine.send(Cmd::Pause);
                }
                let r = theme::big_button(ui, "■  STOP", theme::DANGER(), true, sz).on_hover_text("Esc");
                if self.flashing("stop") {
                    theme::lit(ui, r.rect);
                }
                if r.clicked() {
                    self.machine.send(Cmd::Stop);
                }
            });
            if locked {
                egui::Frame::new()
                    .fill(theme::WARN().gamma_multiply(0.15))
                    .stroke(Stroke::new(1.0, theme::WARN()))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Motion on the controller is locked").color(theme::WARN()));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button(super::i18n::t("Unlock")).on_hover_text("Settings → Software → Allow motion").clicked() {
                                    self.cfg.allow_hw_motion = true;
                                    let _ = self.cfg.save(&self.cfg_path);
                                    self.machine.send(Cmd::SetConfig(Box::new(self.cfg.clone())));
                                    self.toast("Motion unlocked");
                                }
                            });
                        });
                    });
            }
            if self.job_outside_bed() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Job runs outside the work area").small().color(theme::DANGER()))
                        .on_hover_text("Some cut or travel (lead-ins and kerf included) goes past the soft limits (Settings → Machine).");
                    match self.inside_shift() {
                        Some(d) => {
                            if ui
                                .add_enabled(!self.busy(), egui::Button::new("Move inside").small())
                                .on_hover_text(format!("Shift every part by X {:+.1} Y {:+.1} mm so the whole job fits", d.x, d.y))
                                .clicked()
                            {
                                self.shift_all(d);
                            }
                        }
                        None => {
                            ui.label(RichText::new("(bigger than the bed)").small().color(theme::MUTED()));
                        }
                    }
                });
            }
            ui.add_space(4.0);
            let frac = if st.op_total > 0 { st.op_index as f32 / st.op_total as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).desired_height(6.0).fill(theme::ACCENT()));
            ui.horizontal(|ui| {
                let est = self.job.as_ref().map(|j| format!(" / {}", fmt_dur(j.est))).unwrap_or_default();
                ui.label(RichText::new(format!("{}{est}", fmt_dur(st.elapsed))).monospace().small())
                    .on_hover_text("Elapsed / estimated");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(n) = self.job.as_ref().map(|j| j.job.paths.len()) {
                        let idle = st.run == RunState::Idle;
                        if ui.add_enabled(idle && self.start_path > 0, egui::Button::new("|<").small()).on_hover_text("Start from the first path").clicked() {
                            self.start_path = 0;
                        }
                        if ui.add_enabled(idle && self.start_path + 1 < n, egui::Button::new(">").small()).clicked() {
                            self.start_path += 1;
                        }
                        ui.label(RichText::new(format!("path {}/{}", self.start_path + 1, n)).monospace().small())
                            .on_hover_text("Path the job starts at");
                        if ui.add_enabled(idle && self.start_path > 0, egui::Button::new("<").small()).clicked() {
                            self.start_path -= 1;
                        }
                    }
                });
            });
            let range_on = self.cfg.ui.show_path_range || !self.path_range.is_empty();
            if let Some(n) = self.job.as_ref().map(|j| j.job.paths.len()).filter(|_| range_on) {
                // Paths to cut, like pages to print: "1-5, 7, 10".
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Paths").small().color(theme::MUTED()));
                    let bad = mp_core::toolpath::parse_path_range(&self.path_range, n).err();
                    let w = ui.available_width() - 70.0;
                    let edit = egui::TextEdit::singleline(&mut self.path_range)
                        .hint_text("all  (e.g. 1-5, 7, 10)")
                        .desired_width(w.max(60.0))
                        .text_color_opt(bad.as_ref().map(|_| theme::DANGER()));
                    let tip = match &bad {
                        Some(e) => format!("Not understood: {e}"),
                        None => format!("Only these paths are cut, like pages to print: 1-5, 7, 10 (paths 1–{n}; empty = all). Numbers as on the sheet."),
                    };
                    ui.add_enabled(st.run == RunState::Idle, edit).on_hover_text(tip);
                    if !self.path_range.is_empty() {
                        let count = mp_core::toolpath::parse_path_range(&self.path_range, n).map_or(0, |k| k.iter().filter(|&&b| b).count());
                        ui.label(RichText::new(format!("{count}/{n}")).small().monospace().color(theme::ACCENT()));
                        if ui.small_button("✕").on_hover_text("Cut all paths").clicked() {
                            self.path_range.clear();
                        }
                    }
                });
            }
            if self.offline() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Sim speed").small().color(theme::MUTED()));
                    if ui
                        .add(egui::Slider::new(&mut self.sim_speed, 0.5..=50.0).logarithmic(true).suffix("×").max_decimals(1))
                        .changed()
                    {
                        // Snaps to real speed.
                        if (self.sim_speed - 1.0).abs() < 0.15 {
                            self.sim_speed = 1.0;
                        }
                        self.machine.send(Cmd::SimSpeed(self.sim_speed));
                    }
                    if ui.add_enabled(self.sim_speed != 1.0, egui::Button::new("1×").small()).on_hover_text("Real speed").clicked() {
                        self.sim_speed = 1.0;
                        self.machine.send(Cmd::SimSpeed(1.0));
                    }
                });
            }
        });
        bg.context_menu(|ui| {
            let mut on = self.cfg.ui.show_path_range;
            if ui.checkbox(&mut on, "Paths range").on_hover_text("A box to cut only some paths, like pages to print: 1-5, 7, 10").changed() {
                self.cfg.ui.show_path_range = on;
                self.save_cfg();
            }
        });
    }

    /// Material preset and process parameters: always visible.
    pub(super) fn params_panel(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let (_, bg) = theme::card_bg(ui, "material", "Material", |ui| {
            ui.horizontal(|ui| {
                // Truncate: a long preset name must not widen the fixed-width panel.
                egui::ComboBox::from_id_salt("preset")
                    .width(ui.available_width() - 56.0)
                    .truncate()
                    .selected_text(self.params.name.clone())
                    .show_ui(ui, |ui| {
                        for p in self.presets.clone() {
                            if ui.selectable_label(p.name == self.params.name, &p.name).clicked() {
                                // The material sets speeds and heights; the Cut path
                                // choices (leads, kerf offset, direction, small holes) stay.
                                let o = &self.params;
                                self.params = mp_core::config::CutParams {
                                    lead_in: o.lead_in,
                                    lead_out: o.lead_out,
                                    run_on: o.run_on,
                                    auto_direction: o.auto_direction,
                                    kerf_comp: o.kerf_comp,
                                    small_hole_size: o.small_hole_size,
                                    small_hole_mode: o.small_hole_mode,
                                    small_hole_round_only: o.small_hole_round_only,
                                    ..p
                                };
                                changed = true;
                            }
                        }
                    });
                if ui.button("Save").on_hover_text("Save these values as a preset (name below, or overwrite this one)").clicked() {
                    self.save_preset();
                }
            });
            ui.add_space(2.0);
            let u = format!(" {}", self.unit());
            let p = &mut self.params;
            let lbl = |ui: &mut egui::Ui, t: &str| {
                ui.label(RichText::new(t).small().color(theme::MUTED()));
            };
            // Fixed field widths: the panel has a fixed width and long values
            // ("123.0 V", "6096") must not push it wider.
            const W: f32 = 58.0;
            egui::Grid::new("params").num_columns(4).spacing(Vec2::new(4.0, 5.0)).show(ui, |ui| {
                lbl(ui, "Cut speed");
                changed |= num_w(ui, W, &mut p.cut_speed, 10.0, "", 0);
                lbl(ui, "Small parts");
                changed |= num_w(ui, W, &mut p.cut_speed2, 10.0, "", 0);
                ui.end_row();
                lbl(ui, "Cut height");
                changed |= num_w(ui, W, &mut p.cut_height, 0.05, &u, 2);
                lbl(ui, "Pierce height");
                changed |= num_w(ui, W, &mut p.pierce_height, 0.05, &u, 2);
                ui.end_row();
                lbl(ui, "Pierce delay");
                let mut ms = p.pierce_time_ms as f64;
                if num_w(ui, W, &mut ms, 10.0, " ms", 0) {
                    p.pierce_time_ms = ms as u32;
                    changed = true;
                }
                ui.label(RichText::new("Min. travel height").small().color(theme::MUTED()))
                    .on_hover_text("Z goes up to at least this height to travel between cuts. If the torch is already higher, it stays there and the machine moves straight away.");
                changed |= num_w(ui, W, &mut p.floating_height, 0.1, &u, 2);
                ui.end_row();
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Speeds mm/min").small().color(theme::MUTED().gamma_multiply(0.7)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_preset_name).hint_text("save as…").desired_width(130.0))
                        .on_hover_text("Name for Save (empty = overwrite this preset)");
                });
            });
        });
        bg.context_menu(|ui| {
            ui.set_min_width(300.0);
            ui.label(RichText::new("Where the files are").strong());
            let open = |ui: &mut egui::Ui, label: &str, path: std::path::PathBuf, hover: &str| {
                ui.horizontal(|ui| {
                    if ui.button(label).on_hover_text(hover).clicked() {
                        // A file: show it selected in its folder; a folder: open it.
                        let _ = if path.is_file() {
                            std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn()
                        } else {
                            let _ = std::fs::create_dir_all(&path);
                            std::process::Command::new("explorer").arg(&path).spawn()
                        };
                        ui.close();
                    }
                });
                ui.label(RichText::new(path.display().to_string()).small().color(theme::MUTED()));
            };
            open(ui, "📁 Material presets", self.preset_dir.clone(), "The saved material presets (one .toml file each)");
            let safe: String = self.params.name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
            let this = self.preset_dir.join(format!("{safe}.toml"));
            if this.is_file() {
                open(ui, "📄 This preset", this, "The file of the preset shown");
            }
            open(ui, "📄 Last cut settings", self.last_cut_path(), "The cut settings used last time (loaded at start-up)");
            open(ui, "📄 Machine settings", self.cfg_path.clone(), "machine.toml: kerf, THC and all the Settings pages");
        });
        if changed {
            self.rebuild_job();
        }
    }

    fn save_preset(&mut self) {
        let name = if self.new_preset_name.trim().is_empty() { self.params.name.clone() } else { self.new_preset_name.trim().to_string() };
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
        let mut p = self.params.clone();
        p.name = name.clone();
        match p.save(&self.preset_dir.join(format!("{safe}.toml"))) {
            Ok(()) => {
                self.params = p;
                self.reload_presets();
                self.new_preset_name.clear();
                self.toast(format!("Saved preset \"{name}\""));
            }
            Err(e) => self.toast(format!("Save failed: {e}")),
        }
    }

    /// Job / Cut path / Layers, as tabs to keep the side panel short.
    pub(super) fn job_tabs(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        theme::card(ui, "", |ui| {
            ui.horizontal(|ui| {
                for (t, name) in [(SideTab::Job, "Job"), (SideTab::CutPath, "Cut path"), (SideTab::Layers, "Layers")] {
                    if ui.selectable_label(self.side_tab == t, RichText::new(name).strong()).clicked() {
                        self.side_tab = t;
                    }
                }
            });
            ui.separator();
            // The cut settings can be set up before a file is opened.
            if self.job.is_none() && self.side_tab == SideTab::CutPath {
                changed = self.cut_path_tab(ui);
                return;
            }
            let Some(j) = &self.job else {
                ui.label(RichText::new("No file loaded").color(theme::MUTED()));
                ui.label(RichText::new("DXF, PLT/HPGL, G-code (TAP/NC/NGC) and MyPlasm 2D").small().color(theme::MUTED()));
                if ui.button("Open file…").clicked() {
                    self.open_dialog();
                }
                return;
            };
            let _ = j;
            changed = match self.side_tab {
                SideTab::Job => self.job_tab(ui),
                SideTab::CutPath => self.cut_path_tab(ui),
                SideTab::Layers => self.layers_tab(ui),
            };
        });
        if changed {
            self.rebuild_job();
        }
    }

    fn job_tab(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let busy = self.busy();
        // Parts in cut order.
        let mut action: Option<(usize, u8)> = None; // 0 select, 1 up, 2 down, 3 remove
        ui.horizontal(|ui| {
            ui.label(RichText::new("Parts · cut order").small().color(theme::MUTED()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy, egui::Button::new("Clear").small()).on_hover_text("Remove all parts (Ctrl+Z brings them back)").clicked() {
                    self.snapshot();
                    self.parts.clear();
                    self.start_path = 0;
                    changed = true;
                    self.view.needs_fit = true;
                }
                if ui.add_enabled(!busy, egui::Button::new("Add…").small()).on_hover_text("Add another file to the sheet").clicked() {
                    self.open_dialog();
                }
                if ui.add(egui::Button::new("Fit").small()).on_hover_text("Fit view (or double-click the view)").clicked() {
                    self.view.needs_fit = true;
                }
            });
        });
        let n = self.parts.len();
        egui::ScrollArea::vertical().id_salt("parts").max_height(300.0).show(ui, |ui| {
            for (k, part) in self.parts.iter().enumerate() {
                ui.horizontal(|ui| {
                    let r = ui
                        .selectable_label(self.is_sel(k), RichText::new(format!("{}. {}", k + 1, part.name)).small())
                        .on_hover_text(format!("{}\nCtrl-click: add / remove · Shift-click: range", part.path.display()));
                    if r.clicked() {
                        let m = ui.input(|i| i.modifiers);
                        action = Some((k, if m.shift { 5 } else if m.command { 4 } else { 0 }));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui.small_button("✕").on_hover_text("Remove").clicked() {
                                action = Some((k, 3));
                            }
                            if ui.add_enabled(k + 1 < n, egui::Button::new("▼").small()).on_hover_text("Cut later").clicked() {
                                action = Some((k, 2));
                            }
                            if ui.add_enabled(k > 0, egui::Button::new("▲").small()).on_hover_text("Cut earlier").clicked() {
                                action = Some((k, 1));
                            }
                        });
                    });
                });
            }
        });
        match action {
            Some((k, 0)) => self.select_only(k),
            Some((k, 4)) => self.select_toggle(k),
            Some((k, 5)) => {
                let from = self.sel;
                self.select_range(from, k);
            }
            Some((k, 1)) => self.reorder_part(k, true),
            Some((k, 2)) => self.reorder_part(k, false),
            Some((k, 3)) => {
                self.remove_part(k);
                self.view.needs_fit = true;
            }
            _ => {}
        }
        let ns = self.selection().len();
        if ns > 1 {
            ui.label(
                RichText::new(format!("{ns} selected · drag to move together · Del removes · Ctrl+C / Ctrl+D copies"))
                    .small()
                    .color(theme::ACCENT()),
            );
        }
        let Some(j) = self.job.as_ref() else { return changed };
        ui.label(
            RichText::new(format!(
                "{} × {} {} · {} pierces · {:.2} m",
                self.fmt_len(j.size.0),
                self.fmt_len(j.size.1),
                self.unit(),
                j.pierces,
                j.cut_len / 1000.0
            ))
            .small()
            .color(theme::MUTED()),
        );
        ui.add_space(2.0);
        let unit = self.unit();
        let imperial = self.cfg.imperial_display;
        let work_offset = self.work_offset;
        // Heads a part can snap to: the torch, and the laser / camera once
        // their offsets are set. The choice is remembered (machine.toml).
        let heads = self.snap_heads();
        self.snap_head = Tool::from_label(&self.cfg.ui.snap_head).filter(|t| heads.contains(t)).unwrap_or(Tool::Torch);
        let mut snap: Option<Anchor> = None;
        let sel = self.sel;
        let mut pick_snap = None;

        let trace_head = self.trace_head();
        let mut trace_pick: Option<Tool> = None;
        let head = self.snap_head.label().to_lowercase();
        let snap_now = self.snap_head;
        let mut lock = self.ratio_lock;
        let Some(part) = self.parts.get_mut(sel) else { return changed };
        ui.label(RichText::new(format!("Selected: {}", part.name)).small().strong());
        let mut trace = false;
        let mut trace_paths = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Scale").small().color(theme::MUTED()));
                let mut pct = part.scale * 100.0;
                if ui.add(egui::DragValue::new(&mut pct).speed(0.5).suffix(" %").range(1.0..=10_000.0).max_decimals(2).update_while_editing(false)).changed() {
                    part.scale = pct / 100.0;
                    changed = true;
                }
                if ui.small_button("100%").clicked() {
                    part.scale = 1.0;
                    changed = true;
                }
                if ui.small_button("in→mm").on_hover_text("Drawing was in inches").clicked() {
                    part.scale = 25.4;
                    changed = true;
                }
            });
            // Size on the sheet; the padlock keeps width and height in step.
            ui.horizontal(|ui| {
                let k = if imperial { 25.4 } else { 1.0 };
                let (lo, hi) = part.bbox;
                let (w0, h0) = (hi.x - lo.x, hi.y - lo.y);
                let quarter = (part.rotate / 90.0).round();
                let square = (part.rotate - quarter * 90.0).abs() < 1e-6;
                // Sheet X is the drawing's X when turned 0 / 180°, its Y at 90 / 270°.
                let x_is_raw_x = (quarter as i64).rem_euclid(2) == 0;
                let size = |ui: &mut egui::Ui, label: &str, v0: f64, along_x: bool, part: &mut super::Part, locked: bool| -> bool {
                    ui.label(RichText::new(label).small().color(theme::MUTED()));
                    let mut v = v0 / k;
                    let r = ui.add(egui::DragValue::new(&mut v).speed(0.5).max_decimals(2).range(0.01..=100_000.0).suffix(format!(" {unit}")).update_while_editing(false));
                    if !r.changed() || v0 < 1e-9 {
                        return false;
                    }
                    let f = v * k / v0;
                    if locked || !square {
                        part.scale *= f;
                    } else if along_x == x_is_raw_x {
                        // The drawing's X: scale, and keep its Y as it was.
                        part.scale *= f;
                        part.stretch /= f;
                    } else {
                        part.stretch *= f;
                    }
                    true
                };
                changed |= size(ui, "W", w0, true, part, lock);
                let pad = if lock { "🔒" } else { "🔓" };
                if ui
                    .selectable_label(lock, pad)
                    .on_hover_text(if square || lock {
                        "Locked: width and height change together (keeps the shape). Unlock to set them on their own."
                    } else {
                        "Width and height on their own only work at 0 / 90 / 180 / 270°"
                    })
                    .clicked()
                {
                    lock = !lock;
                }
                changed |= size(ui, "H", h0, false, part, lock);
                if (part.stretch - 1.0).abs() > 1e-9 && ui.small_button("1:1").on_hover_text("Back to the drawing's own proportions").clicked() {
                    part.stretch = 1.0;
                    changed = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Rotate").small().color(theme::MUTED()));
                let mut a = part.rotate;
                if ui
                    .add(egui::DragValue::new(&mut a).speed(0.5).suffix("°").max_decimals(2))
                    .on_hover_text("Rotation, counter-clockwise. The reference point stays where it is.")
                    .changed()
                {
                    part.rotate = a.rem_euclid(360.0);
                    changed = true;
                }
                if ui.small_button("⟲ 90").on_hover_text("Rotate 90° counter-clockwise").clicked() {
                    part.rotate = (part.rotate + 90.0).rem_euclid(360.0);
                    changed = true;
                }
                if ui.small_button("⟳ 90").on_hover_text("Rotate 90° clockwise").clicked() {
                    part.rotate = (part.rotate - 90.0).rem_euclid(360.0);
                    changed = true;
                }
                if ui.selectable_label(part.mirror, "Mirror ⇔").on_hover_text("Mirror left ↔ right").clicked() {
                    part.mirror = !part.mirror;
                    changed = true;
                }
                if ui.small_button("Mirror ⇕").on_hover_text("Mirror top ↕ bottom (= mirror left ↔ right and turn 180°)").clicked() {
                    part.mirror = !part.mirror;
                    part.rotate = (part.rotate + 180.0).rem_euclid(360.0);
                    changed = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Snap to").small().color(theme::MUTED()));
                for &t in &heads {
                    let name = t.label().to_lowercase();
                    if ui
                        .selectable_label(snap_now == t, t.label())
                        .on_hover_text(format!("The grid below and the handles on the part put that point of the part where the {name} points now (remembered)"))
                        .clicked()
                    {
                        pick_snap = Some(t);
                    }
                }
                if heads.len() == 1 {
                    ui.label(RichText::new("(laser / camera: set their offsets in Settings)").small().color(theme::MUTED()));
                }
            });
            ui.horizontal(|ui| {
                egui::Grid::new("anchor").spacing(Vec2::splat(2.0)).show(ui, |ui| {
                    for r in (0..3u8).rev() {
                        for c in 0..3u8 {
                            let a = Anchor::Grid(c, r);
                            let on = part.anchor == a;
                            let b = egui::Button::selectable(on, if on { "●" } else { "○" }).min_size(Vec2::splat(22.0));
                            if ui.add(b).on_hover_text(format!("Put the part's {} where the {head} points now", anchor_name(a).to_lowercase())).clicked() {
                                snap = Some(a);
                            }
                        }
                        ui.end_row();
                    }
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new("Reference point").small().color(theme::MUTED()));
                    ui.label(RichText::new(anchor_name(part.anchor)).color(theme::ACCENT()));
                    // Position of the reference point in work coordinates.
                    let k = if imperial { 25.4 } else { 1.0 };
                    for (axis, v) in [("X", &mut part.place.x), ("Y", &mut part.place.y)] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(axis).small().color(theme::MUTED()));
                            let mut d = *v / k;
                            if ui
                                .add(egui::DragValue::new(&mut d).speed(0.5).max_decimals(2).suffix(format!(" {unit}")))
                                .on_hover_text("Where the reference point sits on the table (work coordinates; the same as machine coordinates unless you set a work origin)")
                                .changed()
                            {
                                *v = d * k;
                                changed = true;
                            }
                        });
                    }
                });
            });

            ui.horizontal_wrapped(|ui| {
                let tn = trace_head.label().to_lowercase();
                if ui
                    .button("Trace outline")
                    .on_hover_text(format!("Run the {tn} once around the whole job, torch off, to check it fits the sheet"))
                    .clicked()
                {
                    trace = true;
                }
                if ui
                    .button("Trace paths")
                    .on_hover_text(format!(
                        "Dry run: the {tn} follows every path in cut order at the cut speeds, torch off, at travel height. \
                         Uses the start path and the Paths range."
                    ))
                    .clicked()
                {
                    trace_paths = true;
                }
                // Only heads that are set up are offered.
                if heads.len() > 1 {
                    for &t in &heads {
                        if ui.selectable_label(trace_head == t, t.label()).on_hover_text(format!("Trace with the {} (remembered)", t.label().to_lowercase())).clicked() {
                            trace_pick = Some(t);
                        }
                    }
                }
            });
        });
        self.ratio_lock = lock;
        if let Some(t) = pick_snap {
            self.set_snap_head(t);
        }
        if let Some(t) = trace_pick {
            self.cfg.ui.trace_head = t.label().into();
            self.save_cfg();
        }
        if let Some(a) = snap {
            if changed {
                self.rebuild_job();
                changed = false;
            }
            self.snap_part(sel, a);
        }
        let _ = work_offset;
        if trace {
            if changed {
                self.rebuild_job();
                changed = false;
            }
            self.trace_outline(self.trace_head());
        }
        if trace_paths {
            if changed {
                self.rebuild_job();
                changed = false;
            }
            self.trace_paths(self.trace_head());
        }
        if self.parts.len() > 1 {
            ui.label(RichText::new("Drag parts in the view to place them; they stay inside the soft limits.").small().color(theme::MUTED()));
        }
        changed
    }

    /// Lead-in / lead-out, kerf, direction and pierce points (MyMiniCam).
    fn cut_path_tab(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let busy = self.busy();
        ui.add_enabled_ui(!busy, |ui| {
            let u = format!(" {}", self.unit());
            egui::Grid::new("leads").num_columns(3).spacing(Vec2::new(8.0, 5.0)).show(ui, |ui| {
                for (label, spec) in [("Lead-in", &mut self.params.lead_in), ("Lead-out", &mut self.params.lead_out)] {
                    ui.label(label);
                    ui.horizontal(|ui| {
                        for k in LeadKind::ALL {
                            if ui.selectable_label(spec.kind == k, k.label()).clicked() {
                                spec.kind = k;
                                changed = true;
                            }
                        }
                    });
                    ui.add_enabled_ui(spec.kind != LeadKind::None, |ui| {
                        changed |= num(ui, &mut spec.length, 0.1, &u, 1);
                    });
                    ui.end_row();
                }
                // Run-on: only without a lead-out (it goes on round over the start).
                if self.params.lead_out.kind == LeadKind::None {
                    ui.label("Run-on").on_hover_text("No lead-out: closed shapes are cut on past the start by this much, so the end joins cleanly");
                    ui.label("");
                    if num(ui, &mut self.params.run_on, 0.1, &u, 1) {
                        self.params.run_on = self.params.run_on.clamp(0.0, 25.0);
                        changed = true;
                    }
                    ui.end_row();
                }
            });
            let mut kerf_changed = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Kerf width").small().color(theme::MUTED()))
                    .on_hover_text("Width of the slot the arc cuts (machine setting, the same for every material)");
                kerf_changed = num(ui, &mut self.cfg.kerf, 0.05, &u, 2);
            });
            let kerf_txt = format!("Kerf offset ({} {} into the scrap)", self.fmt_len(self.cfg.kerf / 2.0), self.unit());
            changed |= ui
                .checkbox(&mut self.params.kerf_comp, kerf_txt)
                .on_hover_text("Offset the cut by half the kerf width, so parts and holes come out at drawn size")
                .changed();
            if kerf_changed {
                self.cfg.kerf = self.cfg.kerf.max(0.0);
                self.save_cfg();
                changed = true;
            }
            let tight = self.job.as_ref().map_or(0, |j| j.cam.iter().filter(|p| p.tight).count());
            if tight > 0 {
                ui.label(
                    RichText::new(format!(
                        "⚠ {tight} hole(s) narrower than 2× the kerf ({} {}): may not cut cleanly (amber)",
                        self.fmt_len(self.cfg.kerf * 2.0),
                        self.unit()
                    ))
                    .small()
                    .color(theme::WARN()),
                )
                .on_hover_text(
                    "The arc takes a kerf off both sides of a hole, so these leave almost no room for the cut: \
                     they tend to come out tapered, undersized or blown out. Drill them, peck or scribe them (Holes up to), \
                     or slow down with Cutting speed 2.",
                );
            }
            if self.params.kerf_comp {
                let failed = self.job.as_ref().map_or(0, |j| j.cam.iter().filter(|p| p.kerf_failed).count());
                if failed > 0 {
                    ui.label(
                        RichText::new(format!("{failed} contour(s) narrower than the kerf: cut on the line (red)"))
                            .small()
                            .color(theme::DANGER()),
                    );
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Holes up to").small().color(theme::MUTED()));
                changed |= num(ui, &mut self.params.small_hole_size, 0.1, " mm", 1);
                egui::ComboBox::from_id_salt("small_hole_mode").selected_text(self.params.small_hole_mode.label()).show_ui(ui, |ui| {
                    let fx = self.cfg.functions.clone();
                    let cur = self.params.small_hole_mode;
                    for m in mp_core::config::SmallHoleMode::ALL.into_iter().filter(|m| m.fitted(&fx) || cur == *m) {
                        changed |= ui.selectable_value(&mut self.params.small_hole_mode, m, m.label()).changed();
                    }
                });
            })
            .response
            .on_hover_text(
                "Holes this size or smaller (largest width of the drawn hole):\n\
                 Cut – as normal\n\
                 Scribe – the scriber marks a + and the circle, to drill later\n\
                 Peck – one plasma pierce at the centre, no contour",
            );
            if self.params.small_hole_mode != mp_core::config::SmallHoleMode::Cut {
                changed |= ui
                    .checkbox(&mut self.params.small_hole_round_only, "Round holes only")
                    .on_hover_text("Only true circles are scribed / pecked (they can be drilled). Small slots, squares and other shapes are cut as normal.")
                    .changed();
                if let Some(j) = &self.job {
                    let n = j.cam.iter().filter(|p| p.role == mp_core::cam::Role::Peck).count()
                        + j.cam.iter().filter(|p| p.role == mp_core::cam::Role::Mark && p.contour.pts.len() == 2).count() / 2;
                    ui.label(RichText::new(format!("{n} small hole(s) {}", if self.params.small_hole_mode == mp_core::config::SmallHoleMode::Peck { "pecked" } else { "scribed" })).small().color(theme::MUTED()));
                }
            }
            changed |= ui.checkbox(&mut self.params.auto_direction, "Auto direction (outlines CW, holes CCW)").changed();
            ui.label(
                RichText::new("Leads go outside outlines and inside holes, shrinking to fit small holes.")
                    .small()
                    .color(theme::MUTED()),
            );
            let n_edits: usize = self.parts.iter().map(|p| p.edits.len()).sum();
            ui.horizontal(|ui| {
                let txt = if self.pick_pierce { "Picking... (Esc)" } else { "Pick pierce points" };
                if ui
                    .add(egui::Button::selectable(self.pick_pierce, txt))
                    .on_hover_text("Click a contour in the view to pierce it there.\nRight-click a contour to flip its lead side.")
                    .clicked()
                {
                    self.pick_pierce = !self.pick_pierce;
                }
                if ui
                    .add_enabled(n_edits > 0, egui::Button::new(format!("Reset ({n_edits})")))
                    .on_hover_text("Forget all picked pierce points and flipped sides")
                    .clicked()
                {
                    for p in &mut self.parts {
                        p.edits.clear();
                    }
                    changed = true;
                }
            });
        });
        changed
    }

    /// Which drawing layers are cut, marked or ignored.
    fn layers_tab(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let busy = self.busy();
        let j = self.job.as_ref().unwrap();
        let layers = j.layers.clone();
        let raw = || self.parts.iter().flat_map(|p| p.raw.iter());
        let defaults: Vec<LayerUse> = layers
            .iter()
            .map(|l| {
                use mp_core::geom::PathKind;
                if raw().any(|p| &p.layer == l && p.kind == PathKind::Mark) {
                    LayerUse::Mark
                } else if raw().any(|p| &p.layer == l && p.kind == PathKind::Pen) {
                    LayerUse::Pen
                } else {
                    LayerUse::Cut
                }
            })
            .collect();
        let counts: Vec<usize> = layers.iter().map(|l| raw().filter(|p| &p.layer == l).count()).collect();
        let scribe_on = self.cfg.functions.scriber_enabled;
        let marker_on = self.cfg.functions.marker_enabled;
        ui.add_enabled_ui(!busy, |ui| {
            // Name on one line (cut short if long, full on hover), the
            // choices under it, so long DXF layer names never widen the panel.
            for (k, l) in layers.iter().enumerate() {
                let name = if l.is_empty() { "(no layer)".to_string() } else { l.clone() };
                let cur = self.layer_use.get(l).copied().unwrap_or(defaults[k]);
                egui::Frame::new().fill(theme::CARD()).corner_radius(egui::CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(&name).small()).truncate())
                        .on_hover_text(format!("{name}\n{} paths", counts[k]));
                    ui.horizontal(|ui| {
                        for u in LayerUse::ALL {
                            // A head that is switched off is not offered.
                            let off = (u == LayerUse::Mark && !scribe_on) || (u == LayerUse::Pen && !marker_on);
                            if off && cur != u {
                                continue;
                            }
                            let text = if off { RichText::new(format!("{} (off)", u.label())).small().color(theme::WARN()) } else { RichText::new(u.label()).small() };
                            if ui.selectable_label(cur == u, text).clicked() && cur != u {
                                self.layer_use.insert(l.clone(), u);
                                changed = true;
                            }
                        }
                        ui.label(RichText::new(format!("{} paths", counts[k])).small().color(theme::MUTED()));
                    });
                });
                ui.add_space(3.0);
            }
        });
        let used = |u: LayerUse| layers.iter().enumerate().any(|(k, l)| self.layer_use.get(l).copied().unwrap_or(defaults[k]) == u);
        let (uses_scribe, uses_pen) = (used(LayerUse::Mark), used(LayerUse::Pen));
        let io = &self.cfg.io;
        let f = &self.cfg.functions;
        if uses_scribe {
            let scribe_steps = self.cfg.scribe_before.iter().any(|s| matches!(*s, mp_core::config::MacroStep::Output(_, true) | mp_core::config::MacroStep::ExpOutput(_, true)))
                || self.during_work_output().is_some();
            let txt = if !scribe_on {
                "Scriber is off (Settings → Functions): scribe layers are left out".to_string()
            } else if scribe_steps && !(io.out1 == OutputMode::Marker || io.out2 == OutputMode::Marker) {
                format!("Scriber switched by its steps or an on-during-work output · offset {:.1}, {:.1} mm · height {:.1} mm", f.scriber_offset[0], f.scriber_offset[1], f.scriber_height)
            } else if io.out1 == OutputMode::Marker || io.out2 == OutputMode::Marker {
                format!("Scriber on OUT{} · offset {:.1}, {:.1} mm · height {:.1} mm", io.marker_output(), f.scriber_offset[0], f.scriber_offset[1], f.scriber_height)
            } else {
                "No output set to \"Scriber\" (Settings → I/O & macros): OUT2 will be used".to_string()
            };
            let warn = !scribe_on || !(scribe_steps || io.out1 == OutputMode::Marker || io.out2 == OutputMode::Marker);
            ui.label(RichText::new(txt).small().color(if warn { theme::WARN() } else { theme::MUTED() }));
        }
        if uses_pen {
            use mp_core::config::MacroStep;
            // An output switched in the marker's own steps works too.
            let step_out = self.cfg.marker_before.iter().find_map(|s| match *s {
                MacroStep::Output(n, true) => Some(format!("OUT{n} (steps)")),
                MacroStep::ExpOutput(n, true) => Some(format!("expander output {n} (steps)")),
                _ => None,
            }).or_else(|| self.during_work_output());
            let txt = if !marker_on {
                "Marker is off (Settings → Functions): marker layers are left out".to_string()
            } else if let Some(out) = io.pen_output().map(|n| format!("OUT{n}")).or(step_out.clone()) {
                format!("Marker on {out} · offset {:.1}, {:.1} mm · height {:.1} mm", f.marker_offset[0], f.marker_offset[1], f.marker_height)
            } else {
                "No output set to \"Marker\" (Settings → I/O & macros) or in the marker steps: it moves but nothing switches on".to_string()
            };
            let warn = !marker_on || (io.pen_output().is_none() && step_out.is_none());
            ui.label(RichText::new(txt).small().color(if warn { theme::WARN() } else { theme::MUTED() }));
        }
        if uses_scribe || uses_pen {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Marking speed").small().color(theme::MUTED()));
                changed |= num(ui, &mut self.params.mark_speed, 10.0, " mm/min", 0);
            });
        }
        changed
    }
}

pub(super) fn anchor_name(a: Anchor) -> &'static str {
    match a {
        Anchor::AsDrawn => "Drawing origin",
        Anchor::Grid(c, r) => match (r, c) {
            (0, 0) => "Bottom-left corner",
            (0, 1) => "Bottom edge centre",
            (0, 2) => "Bottom-right corner",
            (1, 0) => "Left edge centre",
            (1, 1) => "Centre",
            (1, 2) => "Right edge centre",
            (2, 0) => "Top-left corner",
            (2, 1) => "Top edge centre",
            _ => "Top-right corner",
        },
    }
}

/// Square jog button with an arrow pointing along `dir` (screen space).
fn jog_button(ui: &mut egui::Ui, size: f32, dir: Vec2, label: &str, enabled: bool, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let down = enabled && resp.is_pointer_button_down_on();
    let fill = if down {
        theme::ACCENT().gamma_multiply(0.45)
    } else if enabled && resp.hovered() {
        theme::HOVER()
    } else {
        theme::CARD_HI()
    };
    let p = ui.painter();
    p.rect_filled(rect, 10.0, fill);
    p.rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, if down { theme::ACCENT() } else { theme::BORDER() }),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let d = dir.normalized();
    let n = Vec2::new(-d.y, d.x);
    let tip = c + d * size * 0.30;
    let base = c + d * size * 0.06;
    let col = if enabled { color } else { color.gamma_multiply(0.3) };
    p.add(egui::Shape::convex_polygon(
        vec![tip, base + n * size * 0.17, base - n * size * 0.17],
        col,
        Stroke::NONE,
    ));
    if !label.is_empty() {
        p.text(c - d * size * 0.24, Align2::CENTER_CENTER, label, FontId::proportional(11.5), theme::MUTED());
    }
    resp
}

/// Torch height card scale: (mm, fraction of the height from the bottom).
/// 4 mm under the plate at the bottom, the plate at 12 %, the distinct preset
/// heights evenly from 32 % to 78 %, the top above the highest height (and Z).
fn height_knots(heights: &[f64], z: f64) -> Vec<(f64, f32)> {
    let mut hs: Vec<f64> = heights.iter().copied().filter(|h| *h > 0.05).collect();
    hs.sort_by(f64::total_cmp);
    hs.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    let mut k = vec![(-4.0, 0.0), (0.0, 0.12)];
    let n = hs.len();
    for (i, h) in hs.iter().enumerate() {
        let f = if n == 1 { 0.55 } else { 0.32 + 0.46 * i as f32 / (n - 1) as f32 };
        k.push((*h, f));
    }
    let high = hs.last().copied().unwrap_or(10.0);
    let top = (high * 1.3).max(high + 4.0).max(z + 2.0).min(high.max(z) + 200.0);
    k.push((top, 1.0));
    k
}

/// Where `mm` sits on the scale (0 = bottom, 1 = top), linear between knots.
fn knot_frac(k: &[(f64, f32)], mm: f64) -> f32 {
    let Some(&(m0, f0)) = k.first() else { return 0.0 };
    if mm <= m0 {
        return f0;
    }
    for w in k.windows(2) {
        let ((a, fa), (b, fb)) = (w[0], w[1]);
        if mm <= b {
            return fa + (fb - fa) * ((mm - a) / (b - a).max(1e-9)) as f32;
        }
    }
    k.last().map_or(1.0, |l| l.1)
}

#[cfg(test)]
mod height_scale_tests {
    use super::*;

    #[test]
    fn cut_and_pierce_stay_apart_under_a_tall_travel_height() {
        let k = height_knots(&[1.5, 3.8, 50.0], 1.5);
        let (cut, pierce, travel) = (knot_frac(&k, 1.5), knot_frac(&k, 3.8), knot_frac(&k, 50.0));
        assert!(pierce - cut > 0.2 && travel - pierce > 0.2, "{cut} {pierce} {travel}");
        assert!(knot_frac(&k, 0.0) < cut && knot_frac(&k, 2.6) > cut && knot_frac(&k, 2.6) < pierce);
        assert!(knot_frac(&k, 120.0) <= 1.0);
    }
}

impl App {
    /// An output that is on for the whole job ("On during work", or an
    /// expander output set to "Running"), which can drive a marker / scriber.
    fn during_work_output(&self) -> Option<String> {
        use mp_core::config::{ExpOutMode, OutputMode};
        let io = &self.cfg.io;
        if io.out1 == OutputMode::DuringWork {
            return Some("OUT1 (during work)".into());
        }
        if io.out2 == OutputMode::DuringWork {
            return Some("OUT2 (during work)".into());
        }
        let e = &self.cfg.expander;
        e.enabled.then(|| e.outputs.iter().position(|o| o.mode == ExpOutMode::Running)).flatten().map(|i| format!("expander output {} (during work)", i + 1))
    }
}