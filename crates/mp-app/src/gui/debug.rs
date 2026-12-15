//! Debug window (Settings → Software → Debug, advanced): test every input,
//! output and flag by hand, plus the raw controller numbers and the log.
//! Forced items are released when a job or homing starts, or when the
//! window closes.

use super::*;
use egui::RichText;
use mp_core::config::{Rule, INPUT_NAMES, LIMIT_ENDS};

/// Rule names in the machine's `rules_active` order (parents first).
fn rule_names(rules: &[Rule], depth: usize, out: &mut Vec<(usize, String, bool)>) {
    for r in rules {
        out.push((depth, r.name.clone(), r.enabled));
        rule_names(&r.children, depth + 1, out);
    }
}

impl App {
    pub(super) fn debug_window(&mut self, ctx: &egui::Context) {
        let shown = self.cfg.ui.debug && self.cfg.ui.advanced;
        if !shown {
            if self.st.forced_in != 0 || self.st.exp_forced != [0; 3] {
                self.machine.send(Cmd::ReleaseForced);
            }
            return;
        }
        let st = self.st.clone();
        let sim = self.offline();
        let mut cmds: Vec<Cmd> = vec![];
        let mut open = true;
        let mut rerun = false;
        egui::Window::new("Debug").open(&mut open).order(if st.estop { egui::Order::Tooltip } else { egui::Order::Middle }).default_width(460.0).default_height(620.0).show(ctx, |ui| {
            let small = |ui: &mut egui::Ui, s: &str| {
                ui.label(RichText::new(s).small().color(theme::MUTED()));
            };
            let mono = |ui: &mut egui::Ui, s: String| {
                ui.label(RichText::new(s).monospace().size(12.0));
            };
            ui.horizontal(|ui| {
                small(ui, if sim { "Simulation: inputs close like real switches." } else { "Forced items stay forced until Release all." });
                let any = st.forced_in != 0 || st.exp_forced != [0; 3];
                if ui.add_enabled(any, egui::Button::new("Release all").small()).clicked() {
                    cmds.push(Cmd::ReleaseForced);
                }
                if ui.button("First-time setup").on_hover_text("Run the questions from the first start again").clicked() {
                    rerun = true;
                }
            });
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                // A small on / off button.
                let toggle = |ui: &mut egui::Ui, on: bool, enabled: bool, on_txt: &str, off_txt: &str| -> bool {
                    let t = RichText::new(if on { on_txt } else { off_txt }).small();
                    ui.add_enabled(enabled, egui::Button::new(t).small().selected(on)).clicked()
                };

                // ---- Controller inputs
                ui.add_space(4.0);
                ui.strong("Controller inputs");
                if st.diag.is_none() && !sim {
                    small(ui, "Connect the controller to read them.");
                }
                egui::Grid::new("dbg_in").num_columns(3).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
                    for (i, name) in INPUT_NAMES.iter().enumerate() {
                        let on = if sim { st.sim_inputs & (1 << i) != 0 } else { st.diag.is_some_and(|g| g.params_loaded() && g.input(i)) };
                        let forced = st.forced_in & (1 << i) != 0;
                        let col = if i == 3 || i == 5 { theme::DANGER() } else { theme::OK() };
                        let nc = if self.cfg.io.inputs_nc[i] { " (NC)" } else { "" };
                        theme::lamp(ui, on, col, &format!("{}  {name}{nc}", i + 1));
                        ui.label(RichText::new(if forced { "forced" } else { "" }).small().color(theme::WARN()));
                        let (a, b) = if sim { ("Open", "Close") } else { ("Release", "Force") };
                        let now = if sim { on } else { forced };
                        if toggle(ui, now, true, a, b) {
                            cmds.push(Cmd::ForceInput { n: i, on: !now });
                        }
                        ui.end_row();
                    }
                });

                // ---- Controller outputs
                ui.add_space(6.0);
                ui.strong("Controller outputs");
                egui::Grid::new("dbg_out").num_columns(2).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
                    for n in [1u8, 2] {
                        let on = if n == 1 { st.out1 } else { st.out2 };
                        let mode = if n == 1 { self.cfg.io.out1 } else { self.cfg.io.out2 };
                        theme::lamp(ui, on, if n == 1 { theme::TORCH() } else { theme::ACCENT() }, &format!("Out{n} · {}", mode.label()));
                        if toggle(ui, on, true, "Switch off", "Switch on") {
                            cmds.push(Cmd::Output { n, on: !on });
                        }
                        ui.end_row();
                    }
                });

                // ---- Expander
                let e = &self.cfg.expander;
                if e.enabled {
                    let (n_out, n_in) = match &st.exp.link {
                        crate::expander::ExpLink::Connected { outputs, inputs, .. } => (*outputs as usize, *inputs as usize),
                        _ => (32, 32),
                    };
                    ui.add_space(6.0);
                    ui.strong("Expander outputs");
                    egui::Grid::new("dbg_eout").num_columns(3).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
                        for (i, o) in e.outputs.iter().enumerate().take(n_out) {
                            let n = i as u8 + 1;
                            let bit = 1u32 << i;
                            let on = st.exp.outputs & bit != 0;
                            theme::lamp(ui, on, theme::ACCENT(), &format!("{n}  {}", e.out_name(n)));
                            ui.label(RichText::new(o.mode.label()).small().color(theme::MUTED()));
                            ui.horizontal(|ui| {
                                let f_on = st.exp_forced[0] & bit != 0;
                                let f_off = st.exp_forced[1] & bit != 0;
                                if ui.add(egui::Button::new(RichText::new("On").small()).small().selected(f_on)).clicked() {
                                    cmds.push(Cmd::ForceExpOutput { n, to: Some(true) });
                                }
                                if ui.add(egui::Button::new(RichText::new("Off").small()).small().selected(f_off)).clicked() {
                                    cmds.push(Cmd::ForceExpOutput { n, to: Some(false) });
                                }
                                if ui.add(egui::Button::new(RichText::new("Auto").small()).small().selected(!f_on && !f_off)).on_hover_text("Back to its setting").clicked() {
                                    cmds.push(Cmd::ForceExpOutput { n, to: None });
                                }
                            });
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.strong("Expander inputs");
                    let esim = st.exp.link == crate::expander::ExpLink::Simulated;
                    egui::Grid::new("dbg_ein").num_columns(3).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
                        for (i, inp) in e.inputs.iter().enumerate().take(n_in) {
                            let n = i as u8 + 1;
                            let on = st.exp.input(n);
                            let forced = st.exp_forced[2] & (1 << i) != 0;
                            theme::lamp(ui, on, theme::OK(), &format!("{n}  {}{}", e.in_name(n), if inp.nc { " (NC)" } else { "" }));
                            ui.label(RichText::new(if forced { "forced" } else { "" }).small().color(theme::WARN()));
                            if esim {
                                // The simulated switch itself (before NC).
                                let raw = on != inp.nc;
                                if toggle(ui, on, true, "Open", "Close") {
                                    cmds.push(Cmd::SimExpInput { n, on: !raw });
                                }
                            } else if toggle(ui, forced, true, "Release", "Force") {
                                cmds.push(Cmd::ForceExpInput { n, on: !forced });
                            }
                            ui.end_row();
                        }
                    });
                }

                // ---- Flags and rules
                if !self.cfg.vars.is_empty() {
                    ui.add_space(6.0);
                    ui.strong("Flags");
                    ui.horizontal_wrapped(|ui| {
                        for (i, v) in self.cfg.vars.iter().enumerate() {
                            let on = st.vars.get(i).copied().unwrap_or(false);
                            let t = RichText::new(format!("{} {}", if on { "●" } else { "○" }, v.name)).small();
                            if ui.add(egui::Button::new(t).small().selected(on)).on_hover_text("Click to switch it").clicked() {
                                cmds.push(Cmd::SetVar { n: i, on: !on });
                            }
                        }
                    });
                }
                if !self.cfg.rules.is_empty() {
                    ui.add_space(6.0);
                    ui.strong("Rules");
                    let mut names = vec![];
                    rule_names(&self.cfg.rules, 0, &mut names);
                    for (k, (depth, name, enabled)) in names.iter().enumerate() {
                        let on = st.rules_active.get(k).copied().unwrap_or(false);
                        ui.horizontal(|ui| {
                            ui.add_space(*depth as f32 * 14.0);
                            let label = if *enabled { name.clone() } else { format!("{name} (off)") };
                            theme::lamp(ui, on, theme::OK(), &label);
                        });
                    }
                }

                // ---- Simulation tests
                if sim {
                    ui.add_space(6.0);
                    ui.strong("Simulation");
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(st.torch, egui::Button::new("Arc goes out").small()).on_hover_text("While cutting: tests ARC auto restart").clicked() {
                            cmds.push(Cmd::SimArcLoss);
                        }
                        if ui.checkbox(&mut self.sim_plate, "Uneven plate").changed() {
                            cmds.push(Cmd::SimPlate(self.sim_plate));
                        }
                    });
                }

                // ---- Raw numbers
                ui.add_space(6.0);
                egui::CollapsingHeader::new(RichText::new("Raw").strong()).default_open(false).show(ui, |ui| {
                    let on = |b: bool| if b { "ON " } else { "off" };
                    let link = match &st.link {
                        Link::Connected { firmware } => format!("USB, firmware {firmware}"),
                        Link::Offline => "offline (simulation)".into(),
                        Link::Error(e) => format!("error: {e}"),
                    };
                    mono(ui, format!("{link}\nretries {}  queue {}/2400  event {}", st.stats.retries, st.queue, st.event));
                    mono(ui, format!("run {:?}  braking {}  waiting cmds {}  feed {:.0} mm/min", st.run, on(st.braking), st.deferred, st.feed));
                    mono(ui, format!("mm     X {:>10.3}  Y {:>10.3}  Z {:>9.3}", st.pos[0], st.pos[1], st.pos[2]));
                    mono(ui, format!("steps  X {:>10}  Y {:>10}  Z {:>9}  A {:>9}", st.steps[0], st.steps[1], st.steps[2], st.steps[3]));
                    mono(ui, format!("origin X {:>10}  Y {:>10}  Z {:>9}  A {:>9}", st.origin[0], st.origin[1], st.origin[2], st.origin[3]));
                    mono(ui, format!("homed X {} Y {} Z {}   work 0 at X {:.2} Y {:.2} Z {:.2}", on(st.homed_axes[0]), on(st.homed_axes[1]), on(st.homed_axes[2]), self.work_offset[0], self.work_offset[1], self.work_offset[2]));
                    if let Some(g) = st.diag {
                        mono(ui, format!("flags 0x{:08X}  arc raw {}  aux raw {}", g.flags, g.arc_raw, g.aux_raw));
                        mono(ui, format!("plasma start {}  RS485 {}  params loaded {}  braking {}", on(g.plasma_start()), if g.rs485_ok() { "ok " } else { "no " }, on(g.params_loaded()), on(g.braking())));
                    }
                    mono(ui, format!("E-STOP lock {}  input {}  torch {}  probing {}", on(st.estop), on(st.estop_input), on(st.torch), on(st.probing)));
                    let ends: Vec<String> = (0..6).map(|k| format!("{} {}", LIMIT_ENDS[k], if st.limits[k] { "CLOSED" } else { "open" })).collect();
                    mono(ui, ends.join("  "));
                    mono(ui, format!("blocked way  X {:+}  Y {:+}   soft limits {}", st.limit_dir[0], st.limit_dir[1], on(self.cfg.soft_limits)));
                    mono(ui, format!("expander {:?}\ninputs  0b{:032b}\noutputs 0b{:032b}", st.exp.link, st.exp.inputs, st.exp.outputs));
                });

                // ---- Log
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.strong("Log");
                    if ui.small_button("Copy all").clicked() {
                        let all: Vec<&str> = st.log.iter().map(String::as_str).collect();
                        ui.ctx().copy_text(all.join("\n"));
                    }
                    if let Some(d) = crate::crash::log_dir() {
                        if ui.small_button("Open log folder").on_hover_text("One file per session (the last 30 kept); send these with a problem report").clicked() {
                            let _ = std::process::Command::new("explorer").arg(&d).spawn();
                        }
                    }
                });
                for l in st.log.iter().rev().take(60) {
                    ui.label(RichText::new(l).monospace().size(11.0).color(theme::MUTED()));
                }
            });
        });
        for c in cmds {
            self.machine.send(c);
        }
        if rerun {
            self.setup = Some(super::setup::Setup::new(&self.cfg));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        if !open {
            self.cfg.ui.debug = false;
            self.save_cfg();
            self.machine.send(Cmd::ReleaseForced);
        }
    }
}
