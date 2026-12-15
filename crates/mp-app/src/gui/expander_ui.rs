//! I/O expander on screen: Settings → Expander, and its lamps in the I/O card.

use super::{theme, App};
use crate::expander::{ExpLink, ExpView, SIM_PORT};
use crate::machine::{Cmd, MachineState};
use eframe::egui::{self, RichText};
use mp_core::config::{ExpInMode, ExpInput, ExpOutMode, ExpOutput, ExpanderConfig, InputMode, MachineConfig, EXP_MAX};

fn link_text(v: &ExpView, cfg: &ExpanderConfig) -> (String, egui::Color32) {
    match &v.link {
        ExpLink::Off => ("Off".into(), theme::MUTED()),
        ExpLink::Simulated => ("Simulated board (no hardware) – click inputs to close them".into(), theme::OK()),
        ExpLink::Waiting => (format!("{}: waiting for the board to answer…", cfg.port), theme::WARN()),
        ExpLink::Connected { name, outputs, inputs } => {
            let fw = if v.firmware.is_empty() { "older sketch, no version" } else { v.firmware.as_str() };
            // The board (from the IDE): shown only when the sketch sends it.
            let board = if v.board.is_empty() { String::new() } else { format!(" · board: {}", crate::expander::board_name(&v.board)) };
            (format!("Connected: {name} on {} ({outputs} outputs, {inputs} inputs){board} · firmware: {fw}", cfg.port), theme::OK())
        }
        ExpLink::Error(e) => (format!("Not connected – {e} (retrying)"), theme::DANGER()),
    }
}

/// How many outputs and inputs the board has (None until one answers).
fn board_counts(v: &ExpView) -> Option<(usize, usize)> {
    match &v.link {
        ExpLink::Connected { outputs, inputs, .. } => Some(((*outputs as usize).min(EXP_MAX), (*inputs as usize).min(EXP_MAX))),
        ExpLink::Simulated => Some((EXP_MAX, EXP_MAX)),
        _ => None,
    }
}

fn in_mode_label(m: ExpInMode, macros: &[String]) -> String {
    match m {
        ExpInMode::Show => "Show only".into(),
        ExpInMode::Required => "Required to cut".into(),
        ExpInMode::Action(InputMode::Macro(i)) => format!("Macro: {}", macros.get(i).map(String::as_str).unwrap_or("(deleted)")),
        ExpInMode::Action(a) => a.label().into(),
    }
}

/// Live lamps (and switches) in the I/O card.
pub(super) fn io_card(app: &mut App, ui: &mut egui::Ui) {
    let cfg = app.cfg.expander.clone();
    let v = app.st.exp.clone();
    let (txt, col) = link_text(&v, &cfg);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Expander").small().strong());
        ui.label(RichText::new(txt).small().color(col));
    });
    let sim = v.link == ExpLink::Simulated;
    // Only what the board has.
    let (n_out, n_in) = board_counts(&v).unwrap_or((EXP_MAX, EXP_MAX));
    let mut cmds = vec![];
    ui.horizontal_wrapped(|ui| {
        for (i, o) in cfg.outputs.iter().enumerate().take(n_out) {
            let n = i as u8 + 1;
            let on = v.outputs & (1 << i) != 0;
            let label = cfg.out_name(n);
            if o.mode == ExpOutMode::Manual {
                let t = RichText::new(format!("{} {label}", if on { "●" } else { "○" })).small().color(if on { theme::ACCENT() } else { theme::TEXT() });
                if ui.add(egui::Button::new(t).small().frame(on)).on_hover_text("Manual output: click to switch it").clicked() {
                    cmds.push(Cmd::ExpOutput { n, on: !on });
                }
            } else {
                theme::lamp(ui, on, theme::ACCENT(), &label);
                ui.add_space(4.0);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (i, inp) in cfg.inputs.iter().enumerate().take(n_in) {
            let n = i as u8 + 1;
            let on = v.input(n);
            let col = if inp.mode == ExpInMode::Required && !on { theme::DANGER() } else { theme::OK() };
            let label = cfg.in_name(n);
            if sim {
                let raw = app_sim_raw(&v, inp, on);
                let t = RichText::new(format!("{} {label}", if on { "●" } else { "○" })).small().color(if on { col } else { theme::TEXT() });
                if ui.add(egui::Button::new(t).small().frame(on)).on_hover_text("Simulated input: click to close / open it").clicked() {
                    cmds.push(Cmd::SimExpInput { n, on: !raw });
                }
            } else if inp.mode == ExpInMode::Required && !on {
                // A required input that is off shows red, lit.
                theme::lamp(ui, true, col, &format!("{label} OFF"));
            } else {
                theme::lamp(ui, on, col, &label);
            }
            ui.add_space(4.0);
        }
    });
    for c in cmds {
        app.machine.send(c);
    }
}

/// Simulated board: whether the switch itself is closed (before NC).
fn app_sim_raw(_v: &ExpView, inp: &ExpInput, active: bool) -> bool {
    active != inp.nc
}

/// Settings → Expander. Returns a command for the machine (test switches).
pub(super) fn settings_page(ui: &mut egui::Ui, c: &mut MachineConfig, st: &MachineState, ports: &mut Vec<String>) -> Option<Cmd> {
    let mut cmd = None;
    let note = |ui: &mut egui::Ui, t: &str| {
        ui.label(RichText::new(t).small().color(theme::MUTED()));
    };
    let section = |ui: &mut egui::Ui, t: &str| {
        ui.add_space(8.0);
        ui.label(RichText::new(t.to_uppercase()).size(11.5).strong().color(theme::TEXT()));
        ui.add_space(2.0);
    };
    note(
        ui,
        "An Arduino, ESP32 or similar board on USB that adds relays, tower lights and sensors. Flash it with \
         firmware/expander/expander.ino (pins are set at the top of the sketch). Outputs can follow the machine \
         (running / paused / stopped lights, torch, air) or be switched by macros (\"Expander out\" steps), the gamepad \
         or a click; inputs can be required to cut (air pressure…) or start, pause, STOP and run macros.",
    );
    let macros: Vec<String> = c.macros.iter().map(|m| m.name.clone()).collect();
    let fx = c.functions.clone();
    let e = &mut c.expander;
    ui.checkbox(&mut e.enabled, "Use an I/O expander");
    ui.add_enabled_ui(e.enabled, |ui| {
        ui.horizontal(|ui| {
            ui.label("Port");
            // Look again every 2 s: a board plugged in now shows up.
            let now = ui.input(|i| i.time);
            let at = ui.ctx().data(|d| d.get_temp::<f64>(egui::Id::NULL.with("exp_ports_at"))).unwrap_or(f64::NEG_INFINITY);
            if ports.is_empty() || now - at > 2.0 {
                *ports = mp_device::serial::list_ports();
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("exp_ports_at"), now));
            }
            let sel = match e.port.as_str() {
                "" => "Choose…".to_string(),
                SIM_PORT => "Simulated (no board)".to_string(),
                p => p.to_string(),
            };
            egui::ComboBox::from_id_salt("exp_port").width(170.0).selected_text(sel).show_ui(ui, |ui| {
                for p in ports.iter() {
                    ui.selectable_value(&mut e.port, p.clone(), p);
                }
                ui.selectable_value(&mut e.port, SIM_PORT.to_string(), "Simulated (no board)");
            });
            if ui.button("⟳").on_hover_text("Look for COM ports again (after plugging the board in)").clicked() {
                *ports = mp_device::serial::list_ports();
            }
            ui.label("Speed");
            egui::ComboBox::from_id_salt("exp_baud").width(90.0).selected_text(e.baud.to_string()).show_ui(ui, |ui| {
                for b in [9_600u32, 57_600, 115_200, 250_000] {
                    ui.selectable_value(&mut e.baud, b, b.to_string());
                }
            });
        })
        .response
        .on_hover_text(
            "The board's COM port (Windows Device Manager → Ports shows which one appears when you plug it in). \
             Not the MyPlasm controller. Speed must match the sketch (115200).",
        );
        ui.checkbox(&mut e.required, "Needed for jobs")
            .on_hover_text("A job won't start unless the board is connected and answering, and pauses if it stops answering while cutting.");
        let (txt, col) = link_text(&st.exp, e);
        ui.label(RichText::new(txt).small().color(col));
        let counts = board_counts(&st.exp);
        match counts {
            Some((o, i)) => {
                ui.label(RichText::new(format!("This board: {o} outputs, {i} inputs. Rows past those are greyed out and do nothing.")).strong());
            }
            None => note(ui, "Pick the port: the board connects and shows how many outputs and inputs it has (up to 32 of each)."),
        }
        note(ui, "The port is tried as soon as you pick it. Save to keep it; the rest takes effect on Save.");
        let (max_out, max_in) = counts.unwrap_or((EXP_MAX, EXP_MAX));
        // A row the board doesn't have: greyed, with a note.
        let gone = |ui: &mut egui::Ui| {
            ui.label(RichText::new("not on this board").small().color(theme::DANGER()))
                .on_hover_text("The connected board has fewer pins: this row is kept but does nothing. Remove it, or use a bigger board.");
        };

        section(ui, &format!("Outputs ({} of {max_out})", e.outputs.len().min(max_out)));
        let mut remove = None;
        egui::Grid::new("exp_outs").num_columns(6).striped(true).show(ui, |ui| {
            for (i, o) in e.outputs.iter_mut().enumerate() {
                let n = i as u8 + 1;
                let ok = i < max_out;
                let on = st.exp.outputs & (1 << i) != 0;
                ui.add_enabled_ui(ok, |ui| theme::lamp(ui, on, theme::ACCENT(), &n.to_string()));
                // add_sized: a Grid squeezes desired_width down to the column's old width.
                ui.add_enabled_ui(ok, |ui| ui.add_sized([180.0, 22.0], egui::TextEdit::singleline(&mut o.name).hint_text(format!("Output {n}"))));
                ui.add_enabled_ui(ok, |ui| {
                egui::ComboBox::from_id_salt(("exp_om", i)).width(170.0).selected_text(o.mode.label()).show_ui(ui, |ui| {
                    for m in ExpOutMode::ALL {
                        ui.selectable_value(&mut o.mode, m, m.label());
                    }
                })
                .response
                .on_hover_text(
                    "Manual / macros: switched by \"Expander out\" macro steps, gamepad buttons or a click.\n\
                     Job running / paused / Not running: tower lights (green / amber / red).\n\
                     E-STOP: on while E-STOP is latched.\n\
                     Machine moving / Homing / Torch on: follow the machine.\n\
                     Air solenoid: on with a job, off \"Air off after\" seconds after it (I/O tab).\n\
                     Job finished: on for 3 s when a job finishes (buzzer).",
                );
                });
                ui.add_enabled_ui(ok, |ui| {
                ui.horizontal(|ui| {
                    if o.mode == ExpOutMode::Manual {
                        ui.checkbox(&mut o.off_on_stop, "off on STOP").on_hover_text("Switch this output off when a job is stopped or E-STOP is hit");
                        if ui.small_button(if on { "Off" } else { "On" }).on_hover_text("Switch it now (test)").clicked() {
                            cmd = Some(Cmd::ExpOutput { n, on: !on });
                        }
                    }
                });
                });
                if ui.small_button("✕").on_hover_text("Remove this output").clicked() {
                    remove = Some(i);
                }
                if ok {
                    ui.label("");
                } else {
                    gone(ui);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            e.outputs.remove(i);
        }
        if e.outputs.len() < max_out && ui.small_button("+ output").clicked() {
            e.outputs.push(ExpOutput::default());
        }

        section(ui, &format!("Inputs ({} of {max_in})", e.inputs.len().min(max_in)));
        let sim = st.exp.link == ExpLink::Simulated;
        let mut remove = None;
        egui::Grid::new("exp_ins").num_columns(6).striped(true).show(ui, |ui| {
            for (i, inp) in e.inputs.iter_mut().enumerate() {
                let n = i as u8 + 1;
                let ok = i < max_in;
                let on = st.exp.input(n);
                ui.add_enabled_ui(ok, |ui| theme::lamp(ui, on, theme::OK(), &n.to_string()));
                ui.add_enabled_ui(ok, |ui| ui.add_sized([180.0, 22.0], egui::TextEdit::singleline(&mut inp.name).hint_text(format!("Input {n}"))));
                ui.add_enabled_ui(ok, |ui| {
                egui::ComboBox::from_id_salt(("exp_im", i)).width(170.0).selected_text(in_mode_label(inp.mode, &macros)).show_ui(ui, |ui| {
                    let cur = inp.mode;
                    ui.selectable_value(&mut inp.mode, ExpInMode::Show, "Show only");
                    ui.selectable_value(&mut inp.mode, ExpInMode::Required, "Required to cut");
                    for a in InputMode::ALL.into_iter().filter(|a| !matches!(a, InputMode::Unused | InputMode::ArcOk) && (a.fitted(&fx) || cur == ExpInMode::Action(*a))) {
                        ui.selectable_value(&mut inp.mode, ExpInMode::Action(a), a.label());
                    }
                    for (k, m) in macros.iter().enumerate() {
                        ui.selectable_value(&mut inp.mode, ExpInMode::Action(InputMode::Macro(k)), format!("Macro: {m}"));
                    }
                })
                .response
                .on_hover_text(
                    "Show only: just shown (macros can still wait for it).\n\
                     Required to cut: must be on to start or resume a job that fires the torch; a running job pauses \
                     when it goes off (air pressure switch, door, water level). If the board stops answering it counts as off.\n\
                     Start, Pause, STOP, Torch / Scriber on (hold button), Macro: like the controller's general inputs.",
                );
                });
                ui.add_enabled(ok, egui::Checkbox::new(&mut inp.nc, "NC")).on_hover_text("Normally closed: counts as on when the circuit opens");
                ui.horizontal(|ui| {
                    if ok && sim && ui.small_button(if on { "Open" } else { "Close" }).on_hover_text("Simulated board: flip this switch").clicked() {
                        cmd = Some(Cmd::SimExpInput { n, on: on == inp.nc });
                    }
                    if ui.small_button("✕").on_hover_text("Remove this input").clicked() {
                        remove = Some(i);
                    }
                });
                if ok {
                    ui.label("");
                } else {
                    gone(ui);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            e.inputs.remove(i);
        }
        if e.inputs.len() < max_in && ui.small_button("+ input").clicked() {
            e.inputs.push(ExpInput::default());
        }
        note(
            ui,
            "Wire inputs as a switch from the pin to GND (the sketch uses the pull-ups). Drive relays through a relay \
             module, never straight from a pin. The board switches every output off if PlasmLogic stops talking to it for 1.5 s.",
        );
    });
    cmd
}
