//! Configuration window: Electronics / Machine / Functions / I/O & macros /
//! Software, after the original MyPlasm configuration dialog. Every option
//! has a hover description.

use super::{theme, App};
use crate::machine::{Cmd, MachineState, RunState};
use eframe::egui::{self, RichText, Vec2};
use mp_core::config::{
    AxisConfig, InputMode, Macro, MacroStep, MachineConfig, OutputMode, INPUT_NAMES, MICROSTEP_CHOICES, PARK_NAMES,
    VOLTAGE_DIVIDERS,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Electronics,
    Machine,
    Functions,
    Io,
    FKeys,
    Logic,
    Gamepad,
    Camera,
    Limits,
    Expander,
    Software,
}

pub struct Draft {
    pub cfg: MachineConfig,
    /// The config as it was when the window opened.
    base: MachineConfig,
    pub tab: Tab,
    /// Backlash test: axis and speed.
    bl_axis: usize,
    bl_feed: f64,
    /// COM ports found (Expander tab).
    ports: Vec<String>,
    /// Keyboard row waiting for a key.
    key_listen: Option<mp_core::config::KeyAction>,
    /// Keys held so far while listening (Ctrl, Alt, Shift, key).
    key_cap: (bool, bool, bool, Option<egui::Key>),
    /// Advanced settings behind the password.
    gate: AdvGate,
}

/// The settings password guards the advanced settings only.
#[derive(Default)]
struct AdvGate {
    /// A password is set and hasn't been given since Settings opened.
    locked: bool,
    /// Password being typed, and whether the last try was wrong.
    asking: Option<(String, bool)>,
}

impl Draft {
    /// Something was changed and not saved.
    pub fn changed(&self) -> bool {
        self.cfg != self.base
    }

    /// The machine coordinates moved (bed made to start at 0).
    pub fn shift_xy(&mut self, dx: f64, dy: f64) {
        self.cfg.shift_xy(dx, dy);
        self.base.shift_xy(dx, dy);
    }

    /// A Keyboard row is waiting for a key (the main window ignores keys).
    pub fn listening(&self) -> bool {
        self.key_listen.is_some()
    }

    pub fn new(cfg: MachineConfig) -> Self {
        let bl_feed = cfg.x.jog_speed / 2.0;
        let locked = !cfg.settings_password.is_empty();
        Self { base: cfg.clone(), cfg, tab: Tab::Machine, bl_axis: 0, bl_feed, ports: vec![], key_listen: None, key_cap: (false, false, false, None), gate: AdvGate { locked, asking: None } }
    }
}

/// What the settings page asks the main window to do.
enum Ask {
    Cmd(Cmd),
    /// Move machine X / Y so the bed starts at 0.
    Shift(f64, f64),
    RunSteps(String, Vec<MacroStep>),
    /// Probe, then lift this far above the plate [mm].
    ProbeTest(f64),
}

/// Number field with a hover description.
fn f(ui: &mut egui::Ui, v: &mut f64, speed: f64, suffix: &str) -> egui::Response {
    ui.add(egui::DragValue::new(v).speed(speed).suffix(suffix).max_decimals(3))
}

/// Grid row label with a description.
fn lbl(ui: &mut egui::Ui, text: &str, tip: &str) {
    ui.label(text).on_hover_text(tip);
}


/// Label for a setting that only partly works (amber).
fn part(t: &str) -> RichText {
    RichText::new(t).color(theme::WARN())
}


fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    // Neutral, so it doesn't read as the amber "partly working" marking.
    ui.label(RichText::new(title.to_uppercase()).size(11.5).strong().color(theme::TEXT()));
    ui.add_space(2.0);
}

fn note(ui: &mut egui::Ui, t: &str) {
    ui.label(RichText::new(t).small().color(theme::MUTED()));
}

/// Optional number: a tick box and the value (or what happens without it).
/// Always the same width, so a grid of them does not jump about as values
/// are typed or switched on.
/// X / Y whose readout counts down from the axis max (home at that end,
/// counting up from the home corner): the max, else None.
fn axis_flips(c: &MachineConfig) -> [Option<f64>; 2] {
    let d = c.homing.corner.dirs();
    [(c.count_from_home && d[0] > 0).then_some(c.x.soft_max), (c.count_from_home && d[1] > 0).then_some(c.y.soft_max)]
}

/// `opt` for an X / Y machine position, shown as the position readout shows
/// it (from the home corner when `flip` = that axis's max).
fn opt_axis(ui: &mut egui::Ui, v: &mut Option<f64>, none: &str, tip: &str, flip: Option<f64>) {
    let Some(m) = flip else { return opt(ui, v, none, tip) };
    let mut shown = v.map(|x| m - x);
    let before = shown;
    opt(ui, &mut shown, none, tip);
    if shown != before {
        *v = shown.map(|s| m - s);
    }
}

fn opt(ui: &mut egui::Ui, v: &mut Option<f64>, none: &str, tip: &str) {
    const W: f32 = 84.0;
    let mut on = v.is_some();
    ui.horizontal(|ui| {
        if ui.checkbox(&mut on, "").on_hover_text(tip).changed() {
            *v = if on { Some(0.0) } else { None };
        }
        let h = ui.spacing().interact_size.y;
        match v {
            Some(x) => {
                ui.add_sized([W, h], egui::DragValue::new(x).speed(0.5).suffix(" mm").max_decimals(2)).on_hover_text(tip);
            }
            None => {
                ui.add_sized([W, h], egui::Label::new(RichText::new(none).color(theme::MUTED()))).on_hover_text(tip);
            }
        }
    });
}

impl App {
    /// Settings button: the everyday tabs open straight away; the password
    /// (if set) is asked only to get into the advanced settings.
    pub(super) fn open_settings(&mut self) {
        if self.settings.is_none() {
            self.settings = Some(Draft::new(self.cfg.clone()));
        }
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let st = self.st.clone();
        let Some(draft) = &mut self.settings else { return };
        let mut open = true;
        let mut action = None::<bool>; // Some(true)=save, Some(false)=cancel
        let mut ask: Option<Ask> = None;
        // "Try it" on a warning screen (Logic tab): shown from the draft.
        let mut show_warn: Option<usize> = None;
        // Fixed size from the screen: a resizable window around a scroll area
        // that fills "available" height grows a little every frame.
        let screen = ctx.content_rect().size();
        let size = egui::vec2((screen.x - 80.0).min(960.0), (screen.y - 120.0).clamp(360.0, 900.0));
        let body_h = size.y - 136.0;
        egui::Window::new("Configuration")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(size)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                // Without "Advanced settings" only the everyday tabs show.
                let advanced = draft.cfg.ui.advanced && !draft.gate.locked;
                let basic = |t: Tab| matches!(t, Tab::Gamepad | Tab::Camera | Tab::Software);
                if !advanced && !basic(draft.tab) {
                    draft.tab = Tab::Software;
                }
                ui.horizontal_wrapped(|ui| {
                    for (t, name, tip) in [
                        (Tab::Electronics, "Electronics", "Inputs, plasma interface, microstepping, limit switches"),
                        (Tab::Machine, "Machine", "Axes, corners, limits, homing, backlash test"),
                        (Tab::Functions, "Functions", "Material sensing, park positions, laser / scribe / marker heads"),
                        (Tab::Io, "I/O & macros", "What outputs and inputs do, safety inputs, air solenoid, macros"),
                        (Tab::Logic, "Logic", "Rules on inputs, machine states and flags; warning screens"),
                        (Tab::FKeys, "F-keys", "F1–F12: park positions or macros, also as buttons in the Tools card"),
                        (Tab::Expander, "Expander", "USB I/O board (Arduino / ESP32): relays, tower lights, sensors"),
                        (Tab::Gamepad, "Controllers", "Gamepads, USB button boxes and the jog wheel (MPG)"),
                        (Tab::Camera, "Camera", "Top-down webcam: crosshair and its offset from the torch"),
                        (Tab::Software, "Software", "Theme, units, connection"),
                    ] {
                        if !advanced && !basic(t) {
                            continue;
                        }
                        if ui.selectable_label(draft.tab == t, RichText::new(super::i18n::t(name)).size(15.0)).on_hover_text(tip).clicked() {
                            draft.tab = t;
                        }
                    }
                });
                if advanced {
                    note(ui, "Hover any setting to see what it does. Settings in amber only work in part.");
                } else {
                    note(ui, "Machine set-up settings are hidden: tick \"Advanced settings\" (Software tab) to see them.");
                }
                ui.separator();
                egui::ScrollArea::vertical().max_height(body_h).min_scrolled_height(body_h).auto_shrink([false, false]).show(ui, |ui| {
                    match draft.tab {
                        Tab::Electronics | Tab::Limits => electronics(ui, &mut draft.cfg, &st),
                        Tab::Machine => ask = machine(ui, draft, &st),
                        Tab::Functions => {
                            ask = functions(ui, &mut draft.cfg);
                            height_map_settings(ui, &mut draft.cfg);
                        }
                        Tab::Io => ask = io(ui, &mut draft.cfg, &st),
                        Tab::FKeys => fkeys(ui, &mut draft.cfg),
                        Tab::Logic => {
                            let (w, c) = logic(ui, &mut draft.cfg, &st);
                            if let Some(i) = w {
                                show_warn = Some(i);
                            }
                            if let Some(c) = c {
                                ask = Some(Ask::Cmd(c));
                            }
                        }
                        Tab::Gamepad => {
                            keys_page(ui, &mut draft.cfg, &mut draft.key_listen, &mut draft.key_cap);
                            ui.add_space(10.0);
                            ui.separator();
                            section(ui, "Gamepad");
                            super::gamepad::settings_page(ui, &mut draft.cfg, &mut self.pad);
                            ui.add_space(10.0);
                            ui.separator();
                            section(ui, "Jog wheel (beta)");
                            super::gamepad::wheel_settings_page(ui, &mut draft.cfg, &mut self.wheel_pad);
                        }
                        Tab::Camera => super::camera::settings_page(ui, &mut draft.cfg.camera, &mut self.cam),

                        Tab::Expander => {
                            if let Some(c) = super::expander_ui::settings_page(ui, &mut draft.cfg, &st, &mut draft.ports) {
                                ask = Some(Ask::Cmd(c));
                            }
                        }
                        Tab::Software => software(ui, &mut draft.cfg, &mut draft.gate),
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if theme::big_button(ui, "Save", theme::OK(), true, Vec2::new(110.0, 32.0)).clicked() {
                        action = Some(true);
                    }
                    if ui.add(egui::Button::new(super::i18n::t("Cancel")).min_size(Vec2::new(90.0, 32.0))).on_hover_text("Close without saving").clicked() {
                        action = Some(false);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if draft.cfg.ui.advanced && !draft.gate.locked && ui.button("Restore factory defaults").on_hover_text("Put every setting back to how it came (Save to keep that)").clicked() {
                            draft.cfg = MachineConfig { allow_hw_motion: false, ..MachineConfig::default() };
                        }
                    });
                });
            });
        if let Some(i) = show_warn {
            // The screen is drawn from the saved settings: preview the draft's.
            if let Some(d) = &self.settings {
                let w = d.cfg.warnings.clone();
                self.preview_warnings = Some(w);
            }
            if !self.warn_open.contains(&i) {
                self.warn_open.insert(0, i);
            }
        }
        match ask {
            Some(Ask::Cmd(Cmd::MeasureTravel)) => {
                // Close Settings so the table can be watched; a small window
                // follows the search.
                self.machine.send(Cmd::MeasureTravel);
                self.settings = None;
                self.bed_win = Some(self.st.travel_seq);
                return;
            }
            Some(Ask::Cmd(c)) => self.machine.send(c),
            Some(Ask::Shift(dx, dy)) => {
                self.shift_bed(dx, dy);
                self.toast("The bed now starts at X 0, Y 0");
            }
            Some(Ask::RunSteps(name, steps)) => self.run_steps(&name, &steps),
            Some(Ask::ProbeTest(lift)) => self.probe_test(lift),
            None => {}
        }
        if !open {
            action = Some(false);
        }
        match action {
            Some(true) => {
                let Draft { mut cfg, base, .. } = self.settings.take().unwrap();
                // The window holds a copy made when it opened: values changed
                // elsewhere since then (the Unlock button, calibration) win
                // unless the user changed them here.
                if cfg.allow_hw_motion == base.allow_hw_motion {
                    cfg.allow_hw_motion = self.cfg.allow_hw_motion;
                }
                if cfg.home_switches == base.home_switches {
                    cfg.home_switches = self.cfg.home_switches;
                }
                // Cards moved or edited on the main window while this was open.
                if cfg.ui.left_cards == base.ui.left_cards && cfg.ui.right_cards == base.ui.right_cards {
                    cfg.ui.left_cards = self.cfg.ui.left_cards.clone();
                    cfg.ui.right_cards = self.cfg.ui.right_cards.clone();
                }
                if cfg.ui.button_cards == base.ui.button_cards {
                    cfg.ui.button_cards = self.cfg.ui.button_cards.clone();
                }
                if cfg.functions.laser_offset == base.functions.laser_offset {
                    cfg.functions.laser_offset = self.cfg.functions.laser_offset;
                }
                if cfg.functions.marker_offset == base.functions.marker_offset {
                    cfg.functions.marker_offset = self.cfg.functions.marker_offset;
                }
                if cfg.functions.scriber_offset == base.functions.scriber_offset {
                    cfg.functions.scriber_offset = self.cfg.functions.scriber_offset;
                }
                if cfg.camera.offset == base.camera.offset {
                    cfg.camera.offset = self.cfg.camera.offset;
                }
                if cfg.camera.cross_px == base.camera.cross_px {
                    cfg.camera.cross_px = self.cfg.camera.cross_px;
                }
                // Card view choices (right-click a card) are made outside.
                if cfg.ui == base.ui {
                    cfg.ui = self.cfg.ui.clone();
                }
                theme::apply(ctx, &cfg.theme);
                self.cfg = cfg.clone();
                match cfg.save(&self.cfg_path) {
                    Ok(()) => self.toast(format!("Saved {}", self.cfg_path.display())),
                    Err(e) => self.toast(format!("Could not save config: {e}")),
                }
                self.machine.send(Cmd::SetConfig(Box::new(cfg)));
                self.rebuild_job();
            }
            Some(false) => {
                // Undo a theme previewed in the window.
                theme::apply(ctx, &self.cfg.theme);
                self.settings = None;
            }
            None => {}
        }
    }
}

fn electronics(ui: &mut egui::Ui, c: &mut MachineConfig, st: &MachineState) {
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        section(ui, "Inputs");
        note(ui, "Tick NC for a switch that opens when it is pressed (normally closed). Check them live in the I/O card.");
        let tips = [
            "Home X switch. Homing drives X onto it (Machine → Homing).",
            "Home Y switch (the first Y motor when there are two).",
            "Home Z switch (top or bottom, Machine → Homing).",
            "Emergency stop. With \"E-STOP input stops everything\" (I/O & macros) PlasmLogic stops jobs, jogs and homing and blocks motion until you release it and press Unlock. Wire the real E-stop so it also cuts the drivers / plasma.",
            "Material detect: the floating head switch or the ohmic contact. Used to find the plate before each pierce (Functions → Material height sensing).",
            "Collision (torch breakaway). With \"Collision input pauses\" (I/O & macros) a running job pauses and a jog stops when it closes.",
            "General input 1: choose what it does in I/O & macros (start, pause, STOP, torch / scriber on while held, a macro, ARC OK…).",
            "General input 2: choose what it does in I/O & macros. \"Wait for ARC OK\" reads ARC OK from this input.",
        ];
        egui::Grid::new("inputs").num_columns(2).striped(true).show(ui, |ui| {
            for (i, n) in INPUT_NAMES.iter().enumerate() {
                lbl(ui, n, tips[i]);
                ui.checkbox(&mut c.io.inputs_nc[i], "NC (normally closed)").on_hover_text(
                    "Normally closed: the input counts as active when the circuit opens. NC switches also trip when a wire breaks.",
                );
                ui.end_row();
            }
        });
        limit_switches(ui, c, st);

        let ui = &mut cols[1];
        section(ui, "Plasma interface (THC)");
        ui.label(RichText::new("THC is in beta. Watch the first cuts and keep a hand on STOP.").small().color(theme::WARN()));
        ui.checkbox(&mut c.thc.interface_enabled, part("Plasma interface enabled")).on_hover_text(
            "Turns the controller's RS485 link to the plasma interface on (arc voltage and RS485 status show in the I/O card). \
             Needed for torch height control. With it on and no interface answering, the controller brakes every move.",
        );
        ui.add_enabled_ui(c.thc.interface_enabled, |ui| {
            ui.checkbox(&mut c.thc.plasma_start_rs485, "Fire the torch through the interface").on_hover_text(
                "The torch (manual Torch button and jobs) closes the interface's \"Plasma start\" contacts over RS485 instead of \
                 switching Output 1. PlasmLogic opens them again on every stop, pause and E-STOP – but if the PC or USB dies mid-cut the \
                 controller keeps them closed, so your E-STOP must also cut the plasma.",
            );
        });
        ui.checkbox(&mut c.thc.wait_arc_ok, "Wait for ARC OK before moving").on_hover_text(if c.thc.torch_via_rs485() {
            "After firing, the job waits until the interface reports an arc voltage of 21–199 V before the pierce delay \
             starts. No arc within 3 s pauses the job."
        } else {
            "After the torch fires, the controller waits for ARC OK on Input 2 before the pierce delay starts."
        });
        let real = "You can try it in the simulator: turn on \"Uneven plate\" in the Torch height card and run a job.";
        egui::Grid::new("thc").num_columns(2).show(ui, |ui| {
            lbl(
                ui,
                "Voltage divider",
                "The divided arc voltage output of your plasma cutter, as its manual writes it: 50:1 = 1 V out for every \
                 50 V of arc (DV terminal). 1:1 (RAW) = the torch voltage wired straight to the interface's ARC HV RAW \
                 terminal, for a cutter with no divided output. With the right ratio the readout shows the real \
                 voltage at the torch.",
            );
            egui::ComboBox::from_id_salt("div").selected_text(div_label(c.thc.voltage_divider)).show_ui(ui, |ui| {
                for d in VOLTAGE_DIVIDERS {
                    ui.selectable_value(&mut c.thc.voltage_divider, d, div_label(d));
                }
            });
            ui.end_row();
            lbl(
                ui,
                "Voltage calibration",
                "Fine trim of the arc voltage, if it differs from a meter on the cutter's arc terminals: 102 % reads 2 % \
                 higher. Same scale as MyPlasm at 100 %.",
            );
            ui.horizontal(|ui| {
                f(ui, &mut c.thc.voltage_calibration_pct, 0.1, " %");
                let now = match &st.diag {
                    Some(g) if c.thc.interface_enabled && g.rs485_ok() && g.arc_raw == 999 => "  now: over range".to_string(),
                    Some(g) if c.thc.interface_enabled && g.rs485_ok() => format!("  now: {} V", g.arc_raw),
                    _ => String::new(),
                };
                note(ui, &format!("reads up to {:.0} V{now}", c.thc.arc_max_volts()));
            });
            ui.end_row();
            // A ratio too low for the cutting voltages reads "over" all through the cut.
            if c.thc.arc_max_volts() < c.thc.voltage_max {
                ui.label("");
                ui.label(
                    RichText::new(format!(
                        "⚠ With {} it reads up to {:.0} V, but the THC window goes to {:.0} V. Pick the ratio your cutter's \
                         divided output uses, or 1:1 (RAW) for the RAW terminal.",
                        div_label(c.thc.voltage_divider),
                        c.thc.arc_max_volts(),
                        c.thc.voltage_max
                    ))
                    .small()
                    .color(theme::WARN()),
                );
                ui.end_row();
            }
            lbl(
                ui,
                "THC speed",
                &format!("How fast THC may move Z to correct the height (0–100). Higher follows a wavy plate better but can \
                          hunt up and down. {real}"),
            );
            ui.add(egui::Slider::new(&mut c.thc.speed, 0..=100));
            ui.end_row();
            lbl(
                ui,
                "Anti-dive",
                &format!(
                    "Holds the height while the machine is more than this much slower than the cut speed – in corners, small \
                     holes and at the end of a cut. Moving slower widens the kerf and stretches the arc, so the voltage \
                     rises; without anti-dive THC reads that as \"too high\" and dives the torch into the plate. \
                     8 % = THC only corrects at 92 % of the cut speed or more. {real}"
                ),
            );
            f(ui, &mut c.thc.anti_dive_pct, 0.5, " %");
            ui.end_row();
            lbl(
                ui,
                "Voltage window",
                &format!(
                    "THC holds the height when the voltage is outside this range: no arc, or running off the edge of the \
                     plate / over a hole (the voltage shoots up), so it does not dive. {real}"
                ),
            );
            ui.horizontal(|ui| {
                f(ui, &mut c.thc.voltage_min, 1.0, " V");
                ui.label("–");
                f(ui, &mut c.thc.voltage_max, 1.0, " V");
            });
            ui.end_row();
            lbl(
                ui,
                "THC run by",
                "Software: PlasmLogic reads the voltage and moves Z (tested in simulation). \
                 Controller: the controller's own THC moves Z, like MyPlasm (cuts go as XY-only moves). Not tested on a machine yet.",
            );
            egui::ComboBox::from_id_salt("thcmode").selected_text(c.thc.mode.label()).show_ui(ui, |ui| {
                for m in mp_core::config::ThcMode::ALL {
                    ui.selectable_value(&mut c.thc.mode, m, m.label());
                }
            });
            ui.end_row();
            if c.thc.mode == mp_core::config::ThcMode::Controller {
                lbl(ui, "  Pause if Z drops", "Pause the job when the torch goes this far below the cut height (a wrong voltage reading drives it down).");
                f(ui, &mut c.thc.guard_below_mm, 0.1, " mm below cut height");
                ui.end_row();
                lbl(ui, "  Pause if Z rises", "Pause the job when the torch goes this far above the cut height.");
                f(ui, &mut c.thc.guard_above_mm, 0.1, " mm above cut height");
                ui.end_row();
                lbl(ui, "  Wait before correcting", "After each move starts, the controller waits this long before it corrects (controller ticks, MyPlasm uses about 20).");
                ui.add(egui::DragValue::new(&mut c.thc.fw_delay).speed(1).range(0..=10_000));
                ui.end_row();
            }
        });
        if c.thc.mode == mp_core::config::ThcMode::Controller {
            match c.thc.controller_thc_blocked(c.homing.dual_y) {
                Some(why) => {
                    ui.label(RichText::new(format!("Controller THC {why}.")).small().color(theme::WARN()));
                }
                None => note(ui, "Controller THC needs a target voltage in the Torch height card. Home Z first: its count starts at the lowest Z."),
            }
        }
        ui.checkbox(&mut c.thc.high_speed, "High speed THC").on_hover_text(format!("Lets THC move Z twice as fast. {real}"));
        note(ui, "THC on/off and the target voltage are in the Torch height card (0 V = take the voltage once the arc settles).");
        ui.checkbox(&mut c.thc.arc_auto_restart, "ARC auto restart").on_hover_text(
            "When the arc goes out mid-cut, the torch backs up a little along the cut it has already made (torch off), \
             re-fires there – inside the kerf, over a slot already cut, so no new pierce hole – cuts forward over the gap \
             and carries on. Limits stop it from firing over and over on a bad tip or a lost ground: then the job pauses \
             as usual. Needs ARC OK: the Plasma Interface torch, or Input 1/2 set to \"ARC OK\".",
        );
        if c.thc.arc_auto_restart {
            egui::Grid::new("restart").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                lbl(ui, "Back up", "How far back along the cut to re-fire. A few mm: far enough to be over the kerf the arc already cut, so it fires into a slot and not on solid plate.");
                f(ui, &mut c.thc.restart_backup_mm, 0.1, " mm");
                ui.end_row();
                lbl(ui, "Wait before re-firing", "Torch off this long before it fires again: lets the torch cool and the air purge, and gives the plasma unit time to be ready for a new start.");
                ui.add(egui::DragValue::new(&mut c.thc.restart_delay_ms).speed(10).range(0..=10000).suffix(" ms"));
                ui.end_row();
                lbl(ui, "Pierce delay on restart", "Wait after re-firing before moving. Usually 0: it fires into the kerf, there is nothing to pierce. Raise it a little if the cut does not catch up over the gap.");
                ui.add(egui::DragValue::new(&mut c.thc.restart_pierce_ms).speed(10).range(0..=10000).suffix(" ms"));
                ui.end_row();
                lbl(ui, "Most restarts per contour", "After this many restarts on one contour, a lost arc pauses the job instead – something is wrong (tip, ground, air), and it should not keep trying.");
                ui.add(egui::DragValue::new(&mut c.thc.restart_max_per_path).speed(0.05).range(0..=10));
                ui.end_row();
                ui.checkbox(&mut c.thc.restart_limit_job, "Also limit restarts per job")
                    .on_hover_text("Off: only the restarts on each contour count, and every new contour starts again from 0.");
                ui.add_enabled(c.thc.restart_limit_job, egui::DragValue::new(&mut c.thc.restart_max_per_job).speed(0.1).range(0..=100))
                    .on_hover_text("After this many restarts in the whole job, a lost arc pauses the job instead.");
                ui.end_row();
                lbl(ui, "Skip if less is left", "The arc went out this close to the end of a contour (often on the lead-out): don't re-fire, just go on to the next one. The part is almost always free by then.");
                f(ui, &mut c.thc.restart_skip_end_mm, 0.1, " mm");
                ui.end_row();
                lbl(ui, "Retries when it won't start", "Plasma Interface torch with \"Wait for ARC OK\": when no arc comes within 3 s at a pierce, fire again this many times (at the same spot, after the wait above) before pausing. 0 = pause straight away.");
                ui.add(egui::DragValue::new(&mut c.thc.start_retries).speed(0.05).range(0..=5));
                ui.end_row();
            });
        }

        section(ui, "Microstepping (steps / motor rev)");
        egui::Grid::new("micro").num_columns(4).show(ui, |ui| {
            for (name, a) in [("X", &mut c.x), ("Y", &mut c.y), ("Z", &mut c.z)] {
                lbl(ui, name, "Steps per motor revolution: must match the DIP switches on the stepper driver.");
                egui::ComboBox::from_id_salt(format!("ms{name}")).width(80.0).selected_text(a.steps_per_rev.to_string()).show_ui(ui, |ui| {
                    for m in MICROSTEP_CHOICES {
                        ui.selectable_value(&mut a.steps_per_rev, m, m.to_string());
                    }
                });
                ui.checkbox(&mut a.invert_dir, "reverse").on_hover_text("This motor turns the other way (flips the axis direction)");
                ui.label(RichText::new(format!("{:.2} steps/mm", a.steps_per_mm())).small().color(theme::MUTED()))
                    .on_hover_text("Steps per revolution ÷ travel per revolution (Machine tab)");
                ui.end_row();
            }
        });
    });
}

fn machine(ui: &mut egui::Ui, draft: &mut Draft, st: &MachineState) -> Option<Ask> {
    let mut ask = None;
    let c = &mut draft.cfg;
    section(ui, "Axes");
    // (label, field, drag speed, suffix, description, amber note)
    type Row = (&'static str, fn(&mut AxisConfig) -> &mut f64, f64, &'static str, &'static str, Option<&'static str>);
    let rows: [Row; 8] = [
        ("Max speed", |a| &mut a.max_speed, 10.0, " mm/min", "Rapid (travel) speed between cuts.", None),
        ("Hand (jog) speed", |a| &mut a.jog_speed, 10.0, " mm/min", "Speed of the jog buttons / arrow keys at 100 % and of \"go to\" moves.", None),
        (
            "Safety speed",
            |a| &mut a.safe_speed,
            10.0,
            " mm/min",
            "Jogs and \"go to\" moves are limited to this speed until the axis is homed (see Homing below), \
             so a machine that does not know where it is cannot crash fast into an end.",
            None,
        ),
        (
            "Acceleration",
            |a| &mut a.accel,
            10.0,
            " mm/s²",
            "How hard the axis speeds up and brakes. Lower is gentler on the motors and the gantry, but a little slower \
             between cuts. 300–1000 suits most machines; above about 1300 makes no difference.",
            None,
        ),
        ("Travel per motor rev", |a| &mut a.mm_per_rev, 0.01, " mm", "How far the axis moves for one motor turn (pinion circumference, or screw pitch × ratio).", None),
        ("Soft limit min", |a| &mut a.soft_min, 1.0, " mm", "Lowest machine coordinate. Homing to a min-side switch makes that switch this value. For Z this is the lowest Z (top of the slats, a negative number): jobs, macros, go-to moves, probing and THC never take the torch below it.", None),
        ("Soft limit max", |a| &mut a.soft_max, 1.0, " mm", "Highest machine coordinate. The bed drawn in the view spans min–max. For Z leave it at 0: Z counts from its home switch, like Mach.", None),
        ("Homing speed", |a| &mut a.homing_speed, 10.0, " mm/min", "Speed of the fast run onto the home switch.", None),
    ];
    egui::Grid::new("axes").num_columns(4).striped(true).spacing(Vec2::new(18.0, 6.0)).show(ui, |ui| {
        ui.label("");
        for (n, col) in [("X  (left/right)", theme::AXIS_X()), ("Y  (front/back)", theme::AXIS_Y()), ("Z  (torch height)", theme::AXIS_Z())] {
            ui.label(RichText::new(n).strong().color(col));
        }
        ui.end_row();
        for (label, get, speed, suf, tip, amber) in rows {
            match amber {
                Some(why) => {
                    ui.label(part(label)).on_hover_text(format!("{tip}\n\n{why}"));
                }
                None => lbl(ui, label, tip),
            }
            f(ui, get(&mut c.x), speed, suf).on_hover_text(tip);
            f(ui, get(&mut c.y), speed, suf).on_hover_text(tip);
            f(ui, get(&mut c.z), speed, suf).on_hover_text(tip);
            ui.end_row();
        }
    });
    note(ui, &format!("Z counts from its home switch (0), down is negative, like Mach. Soft limit min ({:.1} mm) is the lowest Z: right-click Z in the Position card to set it at the slats. Work Z still counts up from the plate.", c.z.soft_min));
    if c.sensing.floating_switch {
        note(ui, &format!("Floating head: set Top of slats {:.1} mm (the switch correction) below where the torch rests on the slats, or probing thin sheet reaches the limit before the switch closes.", c.sensing.switch_correction));
    }
    ui.horizontal(|ui| {
        lbl(ui, "Top of slats (lowest Z)", "Jog the torch down to just above the slats, then Set here. Jobs, probing and THC never take the torch below it.");
        ui.label(RichText::new(format!("{:.1} mm", c.z.soft_min)).monospace());
        let z = st.pos[2];
        if ui
            .add_enabled(st.homed_axes[2] && st.run == RunState::Idle, egui::Button::new(format!("Set here ({z:.1})")))
            .on_disabled_hover_text("Home Z first, so this height means the same next time")
            .clicked()
        {
            c.z.soft_min = z;
        }
    });
    section(ui, "Corners (constant cut speed)");
    ui.horizontal(|ui| {
        lbl(ui, "Full speed through bends up to", "Bends gentler than this keep the full cutting speed (arcs, curves). Sharper corners slow down.");
        ui.add(egui::DragValue::new(&mut c.corner_full_speed_deg).speed(1.0).range(0.0..=120.0).suffix("°"));
    });
    ui.horizontal(|ui| {
        lbl(ui, "Slow down for sharper corners", "How hard sharp corners brake, so the motors don't lose steps.");
        ui.add(egui::Slider::new(&mut c.corner_slowdown, 0.0..=4.0).max_decimals(1))
            .on_hover_text("0 = never slow down, 2 = default (90° corner at ~30 %), 4 = strong");
    });
    section(ui, "Limits");
    ui.checkbox(&mut c.soft_limits, "Use soft limits")
        .on_hover_text("Jogs stop at the soft limits and parts can't be dragged past them. Jobs are checked against them in the Program card.");
    ui.horizontal(|ui| {
        lbl(ui, "Safety margin", "Jobs are checked this far inside the soft limits (head work areas, the out-of-reach red lines and warnings). 0 = right up to the limits.");
        ui.add(egui::DragValue::new(&mut c.safety_margin).range(0.0..=100.0).speed(0.5).suffix(" mm"));
    });
    ui.checkbox(&mut c.jog_gentle_stop, "Gentle jog stop").on_hover_text(
        "Letting go of a jog slows down at the axes' acceleration instead of the controller's hard brake (less shaking). \
         Jogs also slow down into the soft limits. A limit switch, STOP or E-STOP still stops at once.",
    );
    if c.jog_gentle_stop {
        ui.horizontal(|ui| {
            lbl(ui, "Gentle stop at most", "How far a jog may still go after letting go, at full jog speed. Under half speed it stops almost at once; in between it scales with the speed. Shorter = harder stop.");
            ui.add(egui::DragValue::new(&mut c.jog_stop_mm).range(1.0..=100.0).speed(0.5).suffix(" mm"));
        });
    }
    if let Some(a) = bed_size(ui, draft, st) {
        ask = Some(a);
    }
    let c = &mut draft.cfg;

    section(ui, "Homing");
    ui.checkbox(&mut c.home_switches, "Homing switches fitted")
        .on_hover_text("Home X / Home Y / Home Z inputs are wired (Electronics tab: set NC for normally-closed switches). The Home buttons in the Position card use them.");
    ui.checkbox(&mut c.safe_speed_until_homed, "Safety speed until homed").on_hover_text(
        "Jogs and \"go to\" moves of an axis that has not been homed since connecting run at most at its safety speed (Axes above).",
    );
    ui.checkbox(&mut c.count_from_home, "Positions count up from the home corner").on_hover_text("X and Y read 0 at the home corner and count up away from it, so they never go negative on the bed. Only the readouts: drawings are cut the same way round.");
    ui.checkbox(&mut c.zero_xy_on_home, "Set work X / Y 0 after homing").on_hover_text("After X or Y is homed, its work 0 is put where the head point is (the home corner).");
    let h = &mut c.homing;
    egui::Grid::new("homing").num_columns(2).spacing(Vec2::new(18.0, 6.0)).show(ui, |ui| {
        lbl(ui, "Home corner", "Which corner of the table the X and Y switches are at, seen from the front.");
        egui::ComboBox::from_id_salt("corner").selected_text(h.corner.label()).width(240.0).show_ui(ui, |ui| {
            for k in mp_core::config::HomeCorner::ALL {
                ui.selectable_value(&mut h.corner, k, k.label());
            }
        });
        ui.end_row();
        lbl(ui, "Z switch", "Whether the Z home switch is at the top or the bottom of Z travel.");
        ui.horizontal(|ui| {
            ui.radio_value(&mut h.z_up, true, "at the top");
            ui.radio_value(&mut h.z_up, false, "at the bottom");
        });
        ui.end_row();
        lbl(ui, "Order of \"Home all\"", "Axes homed by the All button, in this order. Z first lifts the torch clear before X and Y move.");
        ui.horizontal(|ui| {
            use mp_core::config::Axis;
            for seq in [vec![Axis::Z, Axis::X, Axis::Y], vec![Axis::Z, Axis::Y, Axis::X], vec![Axis::Z], vec![Axis::X, Axis::Y]] {
                let name = seq.iter().map(|a| format!("{a:?}")).collect::<Vec<_>>().join(" → ");
                if ui.selectable_label(c.homing_sequence == seq, name).clicked() {
                    c.homing_sequence = seq;
                }
            }
        });
        ui.end_row();
        lbl(ui, "Back off after the switch", "Distance to move off the switch after touching it (before the slow touch and at the end). X / Y: the switch sits this far outside the bed, so after homing the machine rests on the edge of the bed. Find max bed size uses it too.");
        f(ui, &mut h.backoff, 0.1, " mm");
        ui.end_row();
        lbl(ui, "Slow touch speed", "Speed of the second, accurate touch, as a share of the homing speed.");
        ui.add(egui::DragValue::new(&mut h.slow_pct).speed(0.5).range(2.0..=100.0).suffix(" % of homing speed"));
        ui.end_row();
        lbl(ui, "Fail after", "An axis that runs this far without finding its switch stops with an error. 0 = the axis travel + 50 mm.");
        ui.add(egui::DragValue::new(&mut h.max_travel).speed(1.0).range(0.0..=10000.0).suffix(" mm").custom_formatter(|v, _| if v <= 0.0 { "auto".into() } else { format!("{v:.0} mm") }));
        ui.end_row();
        lbl(ui, "If a move fails, back away", "Homing right at the switch after power-up: the controller sometimes doesn't carry out the move. Back away this much more and try that axis again (twice at most). 0 = off.");
        ui.add(egui::DragValue::new(&mut h.retry_back).speed(0.5).range(0.0..=50.0).suffix(" mm").custom_formatter(|v, _| if v <= 0.0 { "off".into() } else { format!("{v:.0} mm and retry") }));
        ui.end_row();
    });
    ui.checkbox(&mut h.dual_y, "Two Y motors with a switch each (second motor on the A output)").on_hover_text(
        "The second Y motor's driver is wired to the A (4th axis) step/dir output and always gets Y's steps. \
         Homing touches each side's switch on its own, which squares the gantry. \
         If both Y drivers share the Y output instead, leave this off (they cannot be squared).",
    );
    if h.dual_y {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            lbl(ui, "Second Y switch on", "Input the second Y motor's home switch is wired to.");
            egui::ComboBox::from_id_salt("y2in").selected_text(INPUT_NAMES[h.y2_input.min(7)]).show_ui(ui, |ui| {
                for (i, n) in INPUT_NAMES.iter().enumerate() {
                    ui.selectable_value(&mut h.y2_input, i, *n);
                }
            });
            ui.checkbox(&mut h.y2_reverse, "second motor reversed").on_hover_text("Tick if the second Y motor is mounted mirrored");
        });
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.checkbox(&mut h.y_together, "Home both Y motors together").on_hover_text(
                "Both Y motors run to their switches at the same time; each stops at its own switch, which squares the gantry. Off: the slow touch is done one side at a time.",
            );
        });
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            lbl(ui, "Other Y switch within", "Once one Y switch closes, the other must close within this much more travel, or homing stops with an error (a switch not working).");
            ui.add(egui::DragValue::new(&mut h.square_max).speed(0.5).range(1.0..=500.0).suffix(" mm"));
        });
    }
    note(
        ui,
        "Each axis: fast to the switch, back off, slow touch (that point becomes the soft limit on the home side), back off. \
         Home buttons for Z, X, Y, XY and All are in the Position card. Esc / STOP aborts. Homing is lost when the controller reconnects.",
    );

    section(ui, "Backlash test");
    note(
        ui,
        "Moves one axis back and forth by the test distance until STOP, so you can read the play with a dial indicator. \
         Not a machine setting: nothing is compensated.",
    );
    let running = st.backlash.is_some();
    let idle = st.run == RunState::Idle;
    ui.horizontal(|ui| {
        for (i, n) in ["X", "Y", "Z"].iter().enumerate() {
            ui.selectable_value(&mut draft.bl_axis, i, *n).on_hover_text("Axis to move back and forth");
        }
        ui.label("by").on_hover_text("Distance of each move");
        f(ui, &mut c.functions.backlash_test_distance, 0.1, " mm").on_hover_text("Distance of each move (saved)");
        ui.label("at").on_hover_text("Speed of the moves");
        ui.add(egui::DragValue::new(&mut draft.bl_feed).speed(10.0).range(10.0..=20_000.0).suffix(" mm/min")).on_hover_text("Speed of the moves");
        if running {
            if theme::big_button(ui, "STOP", theme::DANGER(), true, Vec2::new(80.0, 26.0)).clicked() {
                ask = Some(Ask::Cmd(Cmd::Stop));
            }
        } else if ui
            .add_enabled(idle, egui::Button::new("Start"))
            .on_hover_text("Start moving from where the machine is now (+ direction first). Esc or STOP ends it.")
            .clicked()
        {
            ask = Some(Ask::Cmd(Cmd::Backlash { axis: draft.bl_axis, dist: c.functions.backlash_test_distance, feed: draft.bl_feed }));
        }
    });
    if let Some((axis, n)) = st.backlash {
        ui.label(RichText::new(format!("{} moving back and forth · {n} cycles", ["X", "Y", "Z"][axis.min(2)])).color(theme::ACCENT()));
    }
    ask
}

fn functions(ui: &mut egui::Ui, c: &mut MachineConfig) -> Option<Ask> {
    let mut ask = None;
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        section(ui, "Material height sensing");
        note(ui, "Finds the plate before each pierce with the Material detect input, then cuts at the preset heights above what it found.");
        let s = &mut c.sensing;
        egui::Grid::new("sense").num_columns(2).show(ui, |ui| {
            ui.checkbox(&mut s.ohmic, "Ohmic sensing")
                .on_hover_text("The nozzle touching the plate closes the Material detect input (ohmic contact). Probes before each pierce.");
            ui.horizontal(|ui| {
                lbl(ui, "correction", "Added to the height where the contact closed (makes up for the reaction time / overshoot).");
                f(ui, &mut s.ohmic_correction, 0.01, " mm");
            });
            ui.end_row();
            ui.checkbox(&mut s.floating_switch, "Floating head switch").on_hover_text(
                "The torch holder floats: pushing it onto the plate closes a switch on the Material detect input. Probes before each pierce.",
            );
            ui.horizontal(|ui| {
                lbl(
                    ui,
                    "correction",
                    "Floating head switch correction: how far the holder travels from touching the plate until the switch closes. \
                     The plate is taken to be this much above where the switch closed. Measure it: lower the torch by hand onto \
                     the plate until the switch just clicks and note how far Z went past first contact.",
                );
                f(ui, &mut s.switch_correction, 0.01, " mm");
            });
            ui.end_row();
            ui.label("");
            ui.horizontal(|ui| {
                if ui
                    .button("Test")
                    .on_hover_text("Probe, then come up this high above the plate. Measure the gap: if it is off, change the correction by the difference. Uses the saved correction: Save after changing it.")
                    .clicked()
                {
                    ask = Some(Ask::ProbeTest(s.test_lift));
                }
                lbl(ui, "come up", "How high above the plate the Test comes up.");
                f(ui, &mut s.test_lift, 0.5, " mm");
            });
            ui.end_row();
            lbl(ui, "Start detecting at", "Z comes down fast to this height above the expected plate, then slowly until the switch closes.");
            f(ui, &mut s.detection_height, 0.1, " mm");
            ui.end_row();
            lbl(ui, "Detection speed", "Speed of the slow search for the plate.");
            f(ui, &mut s.detection_speed, 5.0, " mm/min");
            ui.end_row();
            lbl(ui, "Second touch: lift", "After the first touch Z lifts this far and touches again. 0 = one touch only.");
            f(ui, &mut s.retouch_lift, 0.1, " mm");
            ui.end_row();
            lbl(ui, "Touches agree within", "If the two touches differ by more, the job pauses with a warning.");
            f(ui, &mut s.retouch_tol, 0.01, " mm");
            ui.end_row();
            lbl(ui, "Back off after a touch", "Z lifts this far off the plate when the probe already reads touching, or when the fast part of the search touched, before touching again slowly.");
            f(ui, &mut s.backoff, 0.1, " mm");
            ui.end_row();
            lbl(ui, "Probe input", "The input the plate touch comes in on (ohmic or floating head). Normally Material detect.");
            input_pick(ui, "probe_in", &mut s.probe_input);
            ui.end_row();
            lbl(ui, "External probe input", "A separate probe (touch probe or other sensor) on its own input. Pick it in Height map → Touch with.");
            input_pick(ui, "ext_in", &mut s.ext_input);
            ui.end_row();
            lbl(ui, "External probe offset", "The plate is this far above where the external probe triggers (negative = below).");
            ui.add(egui::DragValue::new(&mut s.ext_offset).speed(0.01).range(-50.0..=50.0).suffix(" mm"));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            lbl(ui, "Next sense distance", "Pierces closer than this to the last probe reuse its plate height instead of probing again (0 = probe every pierce).");
            f(ui, &mut c.functions.next_sense_distance, 1.0, " mm");
        });
        ui.horizontal(|ui| {
            lbl(ui, "Use cutting speed 2 for parts smaller than", "Contours smaller than this (largest width) are cut at the preset's cutting speed 2.");
            f(ui, &mut c.speed2_below_size, 0.5, " mm");
        });

        section(ui, "Park at start / finish");
        note(ui, "Park keys F1–F12 are on the F-keys tab.");
        let flips = axis_flips(c);
    egui::Grid::new("park").num_columns(4).striped(true).show(ui, |ui| {
            ui.label("");
            ui.label("X");
            ui.label("Y");
            ui.label("Z");
            ui.end_row();
            // F1–F4 moved to the F-keys tab (F1–F12).
            for (i, n) in PARK_NAMES.iter().enumerate().skip(4) {
                let tip = "Ticked: go to this machine coordinate. Unticked: keep that axis (Z: top of travel).";
                let (v, what) = if i == 4 {
                    (&mut c.park_at_start, "Ticked: every job first goes here (Z first, then X/Y), before the first pierce.")
                } else {
                    (&mut c.park_at_finish, "Ticked: when a job has finished (not on STOP) the head goes here (Z first, then X/Y), e.g. out of the way for unloading.")
                };
                ui.checkbox(v, *n).on_hover_text(what);
                opt_axis(ui, &mut c.park[i].x, "keep", tip, flips[0]);
                opt_axis(ui, &mut c.park[i].y, "keep", tip, flips[1]);
                opt(ui, &mut c.park[i].z, "max", tip);
                ui.end_row();
            }
        });

        let ui = &mut cols[1];
        let fx = &mut c.functions;
        section(ui, "Heads and extra functions");
        egui::Grid::new("fx").num_columns(2).show(ui, |ui| {
            lbl(ui, "Laser pointer offset X/Y", "From the torch to the laser dot [mm]. Measure it with Calibrate in the Position card.");
            ui.horizontal(|ui| {
                f(ui, &mut fx.laser_offset[0], 0.1, "");
                f(ui, &mut fx.laser_offset[1], 0.1, "");
            });
            ui.end_row();
            ui.checkbox(&mut fx.scriber_enabled, "Scriber").on_hover_text("Scriber fitted. Off: scribe layers are left out and not offered.");
            ui.label("");
            ui.end_row();
            if fx.scriber_enabled {
                lbl(ui, "  offset X/Y", "From the torch to the scribe tip [mm]. Scribe layers run with the torch moved by this much.");
                ui.horizontal(|ui| {
                    f(ui, &mut fx.scriber_offset[0], 0.1, "");
                    f(ui, &mut fx.scriber_offset[1], 0.1, "");
                });
                ui.end_row();
                lbl(ui, "  height", "Work Z height while scribing.");
                f(ui, &mut fx.scriber_height, 0.1, " mm");
                ui.end_row();
                lbl(ui, "  travel height", "Work Z height for moves to and between scribe marks. 0 = the material's travel height.");
                f(ui, &mut fx.scriber_travel_height, 0.1, " mm");
                ui.end_row();
            }
            ui.checkbox(&mut fx.marker_enabled, "Marker").on_hover_text("Marker pen head fitted. Off: marker layers are left out and not offered.");
            ui.label("");
            ui.end_row();
            if fx.marker_enabled {
                lbl(ui, "  offset X/Y", "From the torch to the marker tip [mm]. Marker layers run with the torch moved by this much.");
                ui.horizontal(|ui| {
                    f(ui, &mut fx.marker_offset[0], 0.1, "");
                    f(ui, &mut fx.marker_offset[1], 0.1, "");
                });
                ui.end_row();
                lbl(ui, "  height", "Work Z height while marking.");
                f(ui, &mut fx.marker_height, 0.1, " mm");
                ui.end_row();
                lbl(ui, "  travel height", "Work Z height for moves to and between marker paths. 0 = the material's travel height.");
                f(ui, &mut fx.marker_travel_height, 0.1, " mm");
                ui.end_row();
            }
            lbl(ui, "Delay before start", "Wait this long after Start before anything moves (time to step back).");
            let mut d = fx.delay_before_start_ms as f64;
            ui.add(egui::DragValue::new(&mut d).speed(10.0).suffix(" ms").range(0.0..=60_000.0));
            fx.delay_before_start_ms = d as u32;
            ui.end_row();
        });
    });
    ask
}

/// Step list editor (macros, before firing, after each cut).
/// Names the step editor offers (expander inputs/outputs, warning screens).
struct StepLists {
    exp: mp_core::config::ExpanderConfig,
    warns: Vec<String>,
    vars: Vec<String>,
}

/// Input picker for IF steps and input rules.
fn in_src_combo(ui: &mut egui::Ui, id: String, src: &mut mp_core::config::InSrc, exp: &mp_core::config::ExpanderConfig, vars: &[String]) {
    use mp_core::config::InSrc;
    let label = |s: InSrc| match s {
        InSrc::Var(n) => vars.get(n as usize).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| s.label(exp)),
        _ => s.label(exp),
    };
    egui::ComboBox::from_id_salt(id).width(150.0).selected_text(label(*src)).show_ui(ui, |ui| {
        for s in InSrc::all(exp) {
            ui.selectable_value(src, s, label(s));
        }
        if !vars.is_empty() {
            ui.separator();
            for n in 0..vars.len().min(u8::MAX as usize) {
                let s = InSrc::Var(n as u8);
                ui.selectable_value(src, s, label(s)).on_hover_text("A flag (Settings → Logic → Flags)");
            }
        }
    });
}

/// Picker for one of "My switches".
fn var_combo(ui: &mut egui::Ui, id: String, n: &mut usize, vars: &[String]) {
    let name = |k: usize| vars.get(k).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| format!("Flag {}", k + 1));
    egui::ComboBox::from_id_salt(id).width(150.0).selected_text(name(*n)).show_ui(ui, |ui| {
        for k in 0..vars.len() {
            ui.selectable_value(n, k, name(k));
        }
    });
}

fn steps_editor(ui: &mut egui::Ui, id: &str, steps: &mut Vec<MacroStep>, sl: &StepLists) {
    let exp = &sl.exp;
    let mut act: Option<(usize, u8)> = None; // 0 up, 1 down, 2 remove
    let n = steps.len();
    let mut depth = 0usize;
    for (i, s) in steps.iter_mut().enumerate() {
        // Steps inside an IF are indented.
        if matches!(s, MacroStep::Else | MacroStep::EndIf) {
            depth = depth.saturating_sub(1);
        }
        let indent = depth as f32 * 18.0;
        if matches!(s, MacroStep::If(..) | MacroStep::Else) {
            depth += 1;
        }
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.label(RichText::new(format!("{}.", i + 1)).small().color(theme::MUTED()));
            let mut k = s.kind();
            let was = k;
            egui::ComboBox::from_id_salt(format!("{id}-{i}")).width(96.0).selected_text(MacroStep::KINDS[k]).show_ui(ui, |ui| {
                for (j, name) in MacroStep::KINDS.iter().enumerate() {
                    // Conditions and waiting on inputs belong in Logic.
                    if MacroStep::is_logic_kind(j) && j != was {
                        continue;
                    }
                    // Home only in macro buttons, not inside a job.
                    if j == 16 && !id.starts_with("macro") && j != was {
                        continue;
                    }
                    ui.selectable_value(&mut k, j, *name);
                }
            });
            if MacroStep::is_logic_kind(was) {
                ui.label(RichText::new("⚠").color(theme::WARN()))
                    .on_hover_text("Still runs, but this belongs in Logic now: make a rule (e.g. input OFF → Pause, or Don't start) and remove this step.");
            }
            if k != s.kind() {
                *s = MacroStep::of_kind(k);
            }
            match s {
                MacroStep::ZUp(v) => {
                    f(ui, v, 0.5, " mm").on_hover_text("Up by this much (negative = down) from where Z is");
                }
                MacroStep::ZTo(v) => {
                    f(ui, v, 0.5, " mm").on_hover_text("Work Z height (the plate is 0)");
                }
                MacroStep::ZTop => {
                    note(ui, "top of Z travel");
                }
                MacroStep::Wait(ms) => {
                    let mut d = *ms as f64;
                    ui.add(egui::DragValue::new(&mut d).speed(10.0).range(0.0..=600_000.0).suffix(" ms"));
                    *ms = d as u32;
                }
                MacroStep::Output(o, on) => {
                    ui.selectable_value(o, 1, "OUT1").on_hover_text("OUT1 is the torch");
                    ui.selectable_value(o, 2, "OUT2");
                    ui.checkbox(on, "on");
                }
                MacroStep::MoveBy(dx, dy) => {
                    f(ui, dx, 0.5, "").on_hover_text("X [mm]");
                    f(ui, dy, 0.5, "").on_hover_text("Y [mm]");
                }
                MacroStep::GoTo(x, y) => {
                    f(ui, x, 1.0, "").on_hover_text("Table X [mm] for the torch (machine position, as in the DRO's machine readout)");
                    f(ui, y, 1.0, "").on_hover_text("Table Y [mm] for the torch");
                }
                MacroStep::ExpOutput(o, on) => {
                    let count = exp.outputs.len().max(1) as u8;
                    egui::ComboBox::from_id_salt(format!("{id}-{i}-eo")).width(140.0).selected_text(exp.out_name(*o)).show_ui(ui, |ui| {
                        for n in 1..=count {
                            ui.selectable_value(o, n, exp.out_name(n));
                        }
                    });
                    ui.checkbox(on, "on").on_hover_text("I/O expander output (Settings → Expander). Set the output to \"Manual / macros\".");
                }
                MacroStep::ExpWait(n, on, ms) => {
                    let count = exp.inputs.len().max(1) as u8;
                    egui::ComboBox::from_id_salt(format!("{id}-{i}-ew")).width(140.0).selected_text(exp.in_name(*n)).show_ui(ui, |ui| {
                        for k in 1..=count {
                            ui.selectable_value(n, k, exp.in_name(k));
                        }
                    });
                    ui.checkbox(on, "on").on_hover_text("Wait until the input is on (ticked) or off");
                    let mut d = *ms as f64 / 1000.0;
                    ui.add(egui::DragValue::new(&mut d).speed(0.1).range(0.1..=600.0).suffix(" s max"))
                        .on_hover_text("Longest wait; then the job pauses (Resume waits again)");
                    *ms = (d * 1000.0) as u32;
                }
                MacroStep::If(src, on) => {
                    in_src_combo(ui, format!("{id}-{i}-if"), src, exp, &sl.vars);
                    egui::ComboBox::from_id_salt(format!("{id}-{i}-ifon")).width(50.0).selected_text(if *on { "is ON" } else { "is OFF" }).show_ui(ui, |ui| {
                        ui.selectable_value(on, true, "is ON");
                        ui.selectable_value(on, false, "is OFF");
                    });
                    note(ui, "then…");
                }
                MacroStep::Else => note(ui, "otherwise…"),
                MacroStep::EndIf => note(ui, "end of the IF"),
                MacroStep::Pause => note(ui, "pause; Resume carries on"),
                MacroStep::Stop => note(ui, "stop here"),
                MacroStep::Warn(w) => {
                    let name = |k: usize| sl.warns.get(k).cloned().unwrap_or_else(|| format!("(screen {} missing)", k + 1));
                    egui::ComboBox::from_id_salt(format!("{id}-{i}-w")).width(160.0).selected_text(name(*w)).show_ui(ui, |ui| {
                        for k in 0..sl.warns.len() {
                            ui.selectable_value(w, k, name(k));
                        }
                    });
                    if sl.warns.is_empty() {
                        note(ui, "add screens in Settings → Logic");
                    }
                }
                MacroStep::Home(h) => {
                    for a in mp_core::config::HomeAxes::ALL {
                        ui.selectable_value(h, a, a.label());
                    }
                    if !id.starts_with("macro") {
                        ui.label(RichText::new("⚠").color(theme::WARN())).on_hover_text("Home only runs from a macro button, not in a job");
                    }
                }
                MacroStep::SetVar(n, on) => {
                    var_combo(ui, format!("{id}-{i}-v"), n, &sl.vars);
                    egui::ComboBox::from_id_salt(format!("{id}-{i}-von")).width(50.0).selected_text(if *on { "ON" } else { "OFF" }).show_ui(ui, |ui| {
                        ui.selectable_value(on, true, "ON");
                        ui.selectable_value(on, false, "OFF");
                    });
                    if sl.vars.is_empty() {
                        note(ui, "make one in Settings → Logic → Flags");
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✕").on_hover_text("Remove this step").clicked() {
                    act = Some((i, 2));
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("▼").small()).clicked() {
                    act = Some((i, 1));
                }
                if ui.add_enabled(i > 0, egui::Button::new("▲").small()).clicked() {
                    act = Some((i, 0));
                }
            });
        });
    }
    match act {
        Some((i, 0)) => steps.swap(i, i - 1),
        Some((i, 1)) => steps.swap(i, i + 1),
        Some((i, _)) => {
            steps.remove(i);
        }
        None => {}
    }
    ui.horizontal(|ui| {
        if ui.small_button("+ step").on_hover_text("Add a step: Z moves, wait, output on/off, XY move").clicked() {
            steps.push(MacroStep::Wait(500));
        }
    });
}

/// Settings → F-keys: F1–F12 each off, a park position or a macro.
fn fkeys(ui: &mut egui::Ui, c: &mut MachineConfig) {
    use mp_core::config::FKeyMode;
    note(
        ui,
        "Press the F-key on the keyboard (main window, machine idle) or its button in the Tools card. Park: Z goes up \
         (or to the Z set) first, then X/Y. Positions are machine coordinates (the DRO's \"mach\" readout).",
    );
    ui.add_space(4.0);
    let macros: Vec<String> = c.macros.iter().map(|m| m.name.clone()).collect();
    let tip = "Ticked: go to this machine coordinate. Unticked: keep that axis (Z: top of travel).";
    egui::Grid::new("fkeys").num_columns(6).striped(true).spacing([10.0, 6.0]).min_col_width(40.0).show(ui, |ui| {
        for h in ["Key", "Does", "Button name", "X", "Y", "Z"] {
            ui.label(RichText::new(h).small().color(theme::MUTED()));
        }
        ui.end_row();
        let flips = axis_flips(c);
    for (i, k) in c.fkeys.iter_mut().enumerate() {
            ui.label(RichText::new(format!("F{}", i + 1)).strong());
            let mode_name = |m: FKeyMode| match m {
                FKeyMode::Off => "Off",
                FKeyMode::Park => "Park position",
                FKeyMode::Macro => "Macro",
            };
            egui::ComboBox::from_id_salt(("fk_mode", i)).width(110.0).selected_text(mode_name(k.mode)).show_ui(ui, |ui| {
                for m in [FKeyMode::Off, FKeyMode::Park, FKeyMode::Macro] {
                    ui.selectable_value(&mut k.mode, m, mode_name(m));
                }
            });
            let h = ui.spacing().interact_size.y;
            let hint = match k.mode {
                FKeyMode::Park => "Park",
                FKeyMode::Macro => "macro's name",
                FKeyMode::Off => "",
            };
            ui.add_enabled(k.mode != FKeyMode::Off, egui::TextEdit::singleline(&mut k.label).hint_text(hint).desired_width(120.0).min_size(Vec2::new(120.0, h)))
                .on_hover_text("Name on the button in the Tools card (empty = Park / the macro's name)");
            match k.mode {
                FKeyMode::Park => {
                    opt_axis(ui, &mut k.pos.x, "keep", tip, flips[0]);
                    opt_axis(ui, &mut k.pos.y, "keep", tip, flips[1]);
                    opt(ui, &mut k.pos.z, "top", tip);
                }
                FKeyMode::Macro => {
                    let sel = macros.get(k.macro_idx).cloned().unwrap_or("(pick a macro)".into());
                    egui::ComboBox::from_id_salt(("fk_mac", i)).width(160.0).selected_text(sel).show_ui(ui, |ui| {
                        for (j, m) in macros.iter().enumerate() {
                            ui.selectable_value(&mut k.macro_idx, j, m);
                        }
                    });
                    if macros.is_empty() {
                        note(ui, "make one in I/O & macros");
                    } else {
                        ui.label("");
                    }
                    ui.label("");
                }
                FKeyMode::Off => {
                    for _ in 0..3 {
                        ui.label("");
                    }
                }
            }
            ui.end_row();
        }
    });
}

/// State of a logic input now, as the machine thread sees it.
fn input_now(st: &MachineState, src: mp_core::config::InSrc) -> Option<bool> {
    use mp_core::config::InSrc;
    match src {
        InSrc::Controller(i) => match st.diag {
            Some(g) if g.params_loaded() => Some(g.input(i as usize)),
            Some(_) => None,
            None if st.link == crate::machine::Link::Offline || matches!(st.link, crate::machine::Link::Error(_)) => {
                Some(st.sim_inputs & 1u8.checked_shl(i as u32).unwrap_or(0) != 0)
            }
            None => None,
        },
        InSrc::Expander(n) => Some(st.exp.input(n)),
        InSrc::Var(n) => st.vars.get(n as usize).copied(),
    }
}

/// Settings → Logic: input rules and the warning screens. Returns a warning
/// screen to try out.
/// What the rule editor needs besides the rules themselves.
struct RuleCtx<'a> {
    exp: mp_core::config::ExpanderConfig,
    warns: Vec<String>,
    macros: Vec<String>,
    vars: Vec<mp_core::config::LogicVar>,
    st: &'a MachineState,
    /// Flattened rule number (same order as the machine's `rules_active`).
    flat: usize,
}

/// Stable id of the rule at `path` (indices from the top list down).
fn rule_id(path: &[usize]) -> egui::Id {
    egui::Id::NULL.with(("logic_rule", path.to_vec()))
}

/// Open the rule at `path` the next time it is drawn (a new rule).
fn open_rule(ui: &egui::Ui, path: &[usize]) {
    let mut s = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), rule_id(path), true);
    s.set_open(true);
    s.store(ui.ctx());
}

/// A list of rules (the top level, or the rules inside a rule).
fn rule_list(ui: &mut egui::Ui, rules: &mut Vec<mp_core::config::Rule>, cx: &mut RuleCtx, path: &[usize]) {
    use mp_core::config::Rule;
    let mut remove = None;
    let mut swap = None;
    let n = rules.len();
    for (i, r) in rules.iter_mut().enumerate() {
        let mut p = path.to_vec();
        p.push(i);
        let active = cx.st.rules_active.get(cx.flat).copied().unwrap_or(false);
        cx.flat += 1;
        // Existing rules start folded; new ones are opened by `open_rule`.
        let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), rule_id(&p), false);
        let summary = r.when.describe_with(&cx.exp, &cx.vars);
        state
            .show_header(ui, |ui| {
                let (dot, col) = if !r.enabled {
                    ("○", theme::MUTED())
                } else if active {
                    ("●", theme::WARN())
                } else {
                    ("●", theme::MUTED())
                };
                ui.label(RichText::new(dot).color(col)).on_hover_text(if active { "Holds now" } else { "Doesn't hold now" });
                ui.label(RichText::new(&r.name).strong().color(if r.enabled { theme::TEXT() } else { theme::MUTED() }));
                let short: String = if summary.chars().count() > 60 { summary.chars().take(59).chain(std::iter::once('…')).collect() } else { summary.clone() };
                ui.label(RichText::new(format!("when {short}")).small().color(theme::MUTED())).on_hover_text(&summary);
                if !r.children.is_empty() {
                    ui.label(RichText::new(format!("· {} inside", r.children.len())).small().color(theme::ACCENT()));
                }
            })
            .body(|ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut r.name).desired_width(200.0));
                    ui.checkbox(&mut r.enabled, "on");
                    if ui.add_enabled(i > 0, egui::Button::new("↑").small()).on_hover_text("Move up").clicked() {
                        swap = Some((i, i - 1));
                    }
                    if ui.add_enabled(i + 1 < n, egui::Button::new("↓").small()).on_hover_text("Move down").clicked() {
                        swap = Some((i, i + 1));
                    }
                    if ui.small_button("Delete").on_hover_text("Delete this rule and the rules inside it").clicked() {
                        remove = Some(i);
                    }
                });
                ui.label(RichText::new("When").small().strong());
                cond_ui(ui, &mut r.when, cx, egui::Id::NULL.with(("cond", p.clone())), 0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("for at least").small().color(theme::MUTED()));
                    let mut s = r.hold_ms as f64 / 1000.0;
                    if ui.add(egui::DragValue::new(&mut s).speed(0.05).range(0.0..=600.0).max_decimals(2).suffix(" s")).changed() {
                        r.hold_ms = (s * 1000.0).round() as u32;
                    }
                    ui.label(RichText::new("(0 = at once; stops a flickering switch setting it off)").small().color(theme::MUTED()));
                });
                ui.label(RichText::new("Then").small().strong());
                actions_ui(ui, &mut r.actions, cx, &p);
                ui.label(RichText::new("Rules inside this one (only while it holds)").small().strong());
                ui.indent(("inside", p.clone()), |ui| rule_list(ui, &mut r.children, cx, &p));
            });
        // Rules inside a folded rule still count for the live dots.
        if !egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), rule_id(&p), false).is_open() {
            cx.flat += count_rules(&r.children);
        }
    }
    if let Some(i) = remove {
        rules.remove(i);
    }
    if let Some((a, b)) = swap {
        rules.swap(a, b);
    }
    let label = if path.is_empty() { "+ Add rule" } else { "+ Rule inside" };
    if ui.small_button(label).clicked() {
        rules.push(Rule::default());
        let mut p = path.to_vec();
        p.push(rules.len() - 1);
        open_rule(ui, &p);
    }
}

fn count_rules(rules: &[mp_core::config::Rule]) -> usize {
    rules.iter().map(|r| 1 + count_rules(&r.children)).sum()
}

/// A condition: an input, a machine state, or an all / any group of them.
/// Returns true when the ✕ next to it was pressed.
fn cond_ui(ui: &mut egui::Ui, c: &mut mp_core::config::Cond, cx: &RuleCtx, id: egui::Id, depth: usize) -> bool {
    use mp_core::config::{Cond, InSrc, MachState};
    let mut gone = false;
    match c {
        Cond::Input { src, on } => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("input").small().color(theme::MUTED()));
                in_src_combo(ui, format!("{id:?}src"), src, &cx.exp, &[]);
                ui.selectable_value(on, true, "is ON");
                ui.selectable_value(on, false, "is OFF");
                let (t, col) = match input_now(cx.st, *src) {
                    Some(true) => ("now ON", theme::OK()),
                    Some(false) => ("now OFF", theme::MUTED()),
                    None => ("can't read it now", theme::MUTED()),
                };
                ui.label(RichText::new(t).small().color(col));
                gone = ui.small_button("✕").on_hover_text("Remove").clicked();
            });
        }
        Cond::State { state, is } => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("machine").small().color(theme::MUTED()));
                ui.selectable_value(is, true, "is");
                ui.selectable_value(is, false, "is not");
                egui::ComboBox::from_id_salt(id.with("state")).width(170.0).selected_text(state.label()).show_ui(ui, |ui| {
                    for s in MachState::ALL {
                        ui.selectable_value(state, s, s.label());
                    }
                });
                gone = ui.small_button("✕").on_hover_text("Remove").clicked();
            });
        }
        Cond::Var { n, on } => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("flag").small().color(theme::MUTED()));
                let sel = cx.vars.get(*n).map_or(format!("(switch {} missing)", *n + 1), |v| v.name.clone());
                egui::ComboBox::from_id_salt(id.with("var")).width(170.0).selected_text(sel).show_ui(ui, |ui| {
                    for (j, v) in cx.vars.iter().enumerate() {
                        ui.selectable_value(n, j, &v.name);
                    }
                });
                ui.selectable_value(on, true, "is ON");
                ui.selectable_value(on, false, "is OFF");
                if let Some(v) = cx.st.vars.get(*n) {
                    ui.label(RichText::new(if *v { "now ON" } else { "now OFF" }).small().color(if *v { theme::OK() } else { theme::MUTED() }));
                }
                gone = ui.small_button("✕").on_hover_text("Remove").clicked();
            });
        }
        Cond::Output { exp, n, on } => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("output").small().color(theme::MUTED()));
                let name = |e: bool, k: u8| if e { format!("Expander {}", cx.exp.out_name(k)) } else { format!("OUT{k}") };
                egui::ComboBox::from_id_salt(id.with("out")).width(170.0).selected_text(name(*exp, *n)).show_ui(ui, |ui| {
                    for k in [1u8, 2] {
                        if ui.selectable_label(!*exp && *n == k, name(false, k)).clicked() {
                            (*exp, *n) = (false, k);
                        }
                    }
                    if cx.exp.enabled {
                        for k in 1..=cx.exp.outputs.len().min(32) as u8 {
                            if ui.selectable_label(*exp && *n == k, name(true, k)).clicked() {
                                (*exp, *n) = (true, k);
                            }
                        }
                    }
                });
                ui.selectable_value(on, true, "is ON");
                ui.selectable_value(on, false, "is OFF");
                let now = if *exp { cx.st.exp.outputs & (1u32 << (n.saturating_sub(1))) != 0 } else if *n == 1 { cx.st.out1 } else { cx.st.out2 };
                ui.label(RichText::new(if now { "now ON" } else { "now OFF" }).small().color(if now { theme::OK() } else { theme::MUTED() }));
                gone = ui.small_button("✕").on_hover_text("Remove").clicked();
            });
        }
        Cond::Group { any, not, items } => {
            ui.horizontal(|ui| {
                if depth > 0 {
                    ui.label(RichText::new("group").small().color(theme::MUTED()));
                }
                let mut mode = (*any, *not);
                ui.selectable_value(&mut mode, (false, false), "All of these").on_hover_text("AND: every line below must hold");
                ui.selectable_value(&mut mode, (true, false), "Any of these").on_hover_text("OR: one line below is enough");
                ui.selectable_value(&mut mode, (false, true), "Not all").on_hover_text("NAND: true unless every line below holds");
                ui.selectable_value(&mut mode, (true, true), "None of these").on_hover_text("NOR: true only when no line below holds");
                (*any, *not) = mode;
                if depth > 0 {
                    gone = ui.small_button("✕").on_hover_text("Remove the group").clicked();
                }
            });
            // Items indented behind a bar so the nesting is easy to follow.
            let mut remove = None;
            let bar = if *not { theme::DANGER() } else if *any { theme::ACCENT() } else { theme::OK() };
            egui::Frame::new()
                .stroke(egui::Stroke::NONE)
                .inner_margin(egui::Margin { left: 12, right: 0, top: 0, bottom: 2 })
                .show(ui, |ui| {
                    let top = ui.cursor().top();
                    for (k, it) in items.iter_mut().enumerate() {
                        if cond_ui(ui, it, cx, id.with(k), depth + 1) {
                            remove = Some(k);
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("+ input").clicked() {
                            items.push(Cond::Input { src: InSrc::default(), on: true });
                        }
                        if ui.small_button("+ machine state").clicked() {
                            items.push(Cond::State { state: MachState::Cutting, is: true });
                        }
                        if ui.small_button("+ flag").on_hover_text("One of your flags (Flags, below)").clicked() {
                            items.push(Cond::Var { n: 0, on: true });
                        }
                        if ui.small_button("+ output").on_hover_text("Whether OUT1 / OUT2 or an expander output is on").clicked() {
                            items.push(Cond::Output { exp: false, n: 1, on: true });
                        }
                        if ui.small_button("+ group").on_hover_text("A nested all / any group").clicked() {
                            items.push(Cond::Group { any: !*any, not: false, items: vec![] });
                        }
                    });
                    let x = ui.min_rect().left() - 7.0;
                    ui.painter().line_segment([egui::pos2(x, top), egui::pos2(x, ui.cursor().top())], egui::Stroke::new(2.0, bar.gamma_multiply(0.6)));
                });
            if let Some(k) = remove {
                items.remove(k);
            }
        }
    }
    gone
}

/// The actions of a rule.
fn actions_ui(ui: &mut egui::Ui, acts: &mut Vec<mp_core::config::RuleAction>, cx: &RuleCtx, path: &[usize]) {
    use mp_core::config::RuleAction;
    let mut remove = None;
    ui.indent(("acts", path.to_vec()), |ui| {
        for (k, a) in acts.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let mut kind = a.kind();
                egui::ComboBox::from_id_salt(("act", path.to_vec(), k)).width(160.0).selected_text(RuleAction::KINDS[kind]).show_ui(ui, |ui| {
                    for (j, name) in RuleAction::KINDS.iter().enumerate() {
                        ui.selectable_value(&mut kind, j, *name);
                    }
                });
                if kind != a.kind() {
                    *a = RuleAction::of_kind(kind);
                }
                match a {
                    RuleAction::BlockStart => {
                        note(ui, "while it holds: torch jobs don't start, Resume is refused");
                    }
                    RuleAction::Pause => note(ui, "when it comes true, during a job"),
                    RuleAction::Stop => note(ui, "when it comes true: stop everything"),
                    RuleAction::Warn(w) => {
                        let sel = cx.warns.get(*w).cloned().unwrap_or(format!("(screen {} missing)", *w + 1));
                        egui::ComboBox::from_id_salt(("actw", path.to_vec(), k)).width(180.0).selected_text(sel).show_ui(ui, |ui| {
                            for (j, t) in cx.warns.iter().enumerate() {
                                ui.selectable_value(w, j, t);
                            }
                        });
                        if cx.warns.is_empty() {
                            note(ui, "add a screen below");
                        }
                    }
                    RuleAction::Output { n, on } => {
                        ui.selectable_value(n, 1, "OUT1");
                        ui.selectable_value(n, 2, "OUT2");
                        ui.selectable_value(on, true, "on");
                        ui.selectable_value(on, false, "off");
                    }
                    RuleAction::ExpOutput { n, on } => {
                        let count = cx.exp.outputs.len().clamp(1, mp_core::config::EXP_MAX) as u8;
                        egui::ComboBox::from_id_salt(("acte", path.to_vec(), k)).width(150.0).selected_text(cx.exp.out_name(*n)).show_ui(ui, |ui| {
                            for j in 1..=count {
                                ui.selectable_value(n, j, cx.exp.out_name(j));
                            }
                        });
                        ui.selectable_value(on, true, "on");
                        ui.selectable_value(on, false, "off");
                    }
                    RuleAction::Macro(m) => {
                        let sel = cx.macros.get(*m).cloned().unwrap_or("(pick a macro)".into());
                        egui::ComboBox::from_id_salt(("actm", path.to_vec(), k)).width(180.0).selected_text(sel).show_ui(ui, |ui| {
                            for (j, t) in cx.macros.iter().enumerate() {
                                ui.selectable_value(m, j, t);
                            }
                        });
                        note(ui, "when the machine is free");
                    }
                    RuleAction::SetVar { n, on } => {
                        let sel = cx.vars.get(*n).map_or("(add one under Flags)".to_string(), |v| v.name.clone());
                        egui::ComboBox::from_id_salt(("actv", path.to_vec(), k)).width(170.0).selected_text(sel).show_ui(ui, |ui| {
                            for (j, v) in cx.vars.iter().enumerate() {
                                ui.selectable_value(n, j, &v.name);
                            }
                        });
                        ui.selectable_value(on, true, "ON");
                        ui.selectable_value(on, false, "OFF");
                    }
                }
                if ui.small_button("✕").clicked() {
                    remove = Some(k);
                }
            });
        }
        if let Some(k) = remove {
            acts.remove(k);
        }
        if ui.small_button("+ action").clicked() {
            acts.push(RuleAction::Warn(0));
        }
    });
}

/// Warning screen `i` was deleted: actions pointing past it follow it,
/// ones pointing at it go.
fn rules_drop_warning(rules: &mut [mp_core::config::Rule], i: usize) {
    use mp_core::config::RuleAction;
    for r in rules {
        r.actions.retain(|a| *a != RuleAction::Warn(i));
        for a in &mut r.actions {
            if let RuleAction::Warn(k) = a {
                if *k > i {
                    *k -= 1;
                }
            }
        }
        rules_drop_warning(&mut r.children, i);
    }
}

fn logic(ui: &mut egui::Ui, c: &mut MachineConfig, st: &MachineState) -> (Option<usize>, Option<Cmd>) {
    use mp_core::config::{Cond, LogicVar, MachState, WarnButtons, WarningScreen};
    let mut show = None;
    let mut cmd = None;

    section(ui, "Logic rules");
    note(ui, "WHEN a condition holds  →  THEN do something (once, as it comes true).");
    note(
        ui,
        "Conditions: inputs, machine states (idle, moving, job running, cutting, paused, job starting, first job since power on, \
         macro running…) and flags, in \"all of\" / \"any of\" groups. Actions: don't start, pause, stop, a warning \
         screen (or a RUN / STOP question), outputs, a macro, set a flag. A rule inside a rule only counts while the \
         outer one holds. The dot is lit while a rule holds.",
    );
    ui.add_space(4.0);
    let mut cx = RuleCtx {
        exp: c.expander.clone(),
        warns: c.warnings.iter().map(|w| w.title.clone()).collect(),
        macros: c.macros.iter().map(|m| m.name.clone()).collect(),
        vars: c.vars.clone(),
        st,
        flat: 0,
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        if c.rules.is_empty() {
            note(ui, "No rules yet.");
        }
        rule_list(ui, &mut c.rules, &mut cx, &[]);
    });
    let has_check = c.rules.iter().any(|r| matches!(&r.when, Cond::Group { items, .. } if items.contains(&Cond::State { state: MachState::FirstJob, is: true })));
    if !has_check
        && ui
            .button("+ Check the settings before the first job")
            .on_hover_text("Puts back the ready-made rule: the first job after switching on asks you to check the material and settings (RUN / STOP).")
            .clicked()
    {
        c.add_first_job_check();
    }

    ui.add_space(12.0);
    section(ui, "Flags");
    note(
        ui,
        "On / off flags you name yourself: rules set them (\"Set flag\") and test them (\"+ flag\"), e.g. \
         remember that the air was lost during this job. Click ON / OFF to switch one by hand.",
    );
    let mut remove = None;
    egui::Grid::new("vars").num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
        for (i, v) in c.vars.iter_mut().enumerate() {
            let h = ui.spacing().interact_size.y;
            ui.add_sized([260.0, h], egui::TextEdit::singleline(&mut v.name).hint_text("name"));
            ui.checkbox(&mut v.start_on, "on at start");
            let now = st.vars.get(i).copied();
            match now {
                Some(on) => {
                    let (t, col) = if on { ("ON", theme::OK()) } else { ("OFF", theme::MUTED()) };
                    if ui.add(egui::Button::new(RichText::new(t).strong().color(col)).min_size(Vec2::new(48.0, 0.0))).on_hover_text("Now – click to switch").clicked() {
                        cmd = Some(Cmd::SetVar { n: i, on: !on });
                    }
                }
                None => note(ui, "Save to use it"),
            }
            if ui.small_button("✕").on_hover_text("Delete this flag").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    // A flag that rules or macros use: ask first.
    let ask_id = egui::Id::NULL.with("flag_delete_ask");
    let mut asking: Option<usize> = ui.ctx().data(|d| d.get_temp(ask_id));
    if let Some(i) = remove {
        if flag_uses(c, i) > 0 {
            asking = Some(i);
            remove = None;
        }
    }
    if let Some(i) = asking.filter(|&i| i < c.vars.len()) {
        let n = flag_uses(c, i);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("\"{}\" is used in {n} place{}. Delete it?", c.vars[i].name, if n == 1 { "" } else { "s" })).color(theme::WARN()));
            if ui.button("Delete").on_hover_text("The rule conditions / steps that use it go too").clicked() {
                remove = Some(i);
                asking = None;
            }
            if ui.button("Keep").clicked() {
                asking = None;
            }
        });
    } else {
        asking = None;
    }
    ui.ctx().data_mut(|d| match asking {
        Some(i) => {
            d.insert_temp(ask_id, i);
        }
        None => {
            d.remove::<usize>(ask_id);
        }
    });
    if let Some(i) = remove {
        c.vars.remove(i);
        rules_drop_var(&mut c.rules, i);
        macros_drop_var(c, i);
    }
    if ui.small_button("+ Add a flag").clicked() {
        c.vars.push(LogicVar { name: format!("Flag {}", c.vars.len() + 1), ..Default::default() });
    }

    ui.add_space(16.0);
    section(ui, "Warning screens");
    note(
        ui,
        "Shown by rules and by \"Show warning\" macro steps. OK screens stay up until OK (or close by themselves); RUN / STOP \
         screens pause a running job until you answer.",
    );
    let mut remove = None;
    for (i, w) in c.warnings.iter_mut().enumerate() {
        let col = if w.danger {
            theme::DANGER()
        } else if w.info {
            theme::ACCENT()
        } else {
            theme::WARN()
        };
        let kind = if w.buttons == WarnButtons::RunStop { "  · RUN / STOP" } else { "" };
        let head = RichText::new(format!("{}  {}{kind}", i + 1, w.title)).color(col);
        egui::CollapsingHeader::new(head).id_salt(("warn", i)).default_open(false).show(ui, |ui| {
            egui::Grid::new(("warn_g", i)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Title");
                ui.add(egui::TextEdit::singleline(&mut w.title).desired_width(320.0));
                ui.end_row();
                ui.label("Message");
                ui.add(egui::TextEdit::multiline(&mut w.message).desired_width(320.0).desired_rows(3));
                ui.end_row();
                ui.label("Colour");
                ui.horizontal(|ui| {
                    if ui.selectable_label(!w.danger && w.info, "Blue (info)").clicked() {
                        w.danger = false;
                        w.info = true;
                    }
                    if ui.selectable_label(!w.danger && !w.info, "Amber (warning)").clicked() {
                        w.danger = false;
                        w.info = false;
                    }
                    if ui.selectable_label(w.danger, "Red (danger)").clicked() {
                        w.danger = true;
                        w.info = false;
                    }
                });
                ui.end_row();
                ui.label("Buttons");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut w.buttons, WarnButtons::Ok, "OK");
                    ui.selectable_value(&mut w.buttons, WarnButtons::RunStop, "RUN / STOP")
                        .on_hover_text("A running job pauses while it is up: RUN carries on, STOP stops the job");
                });
                ui.end_row();
                ui.label("Also");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.show_material, "show the material");
                    ui.checkbox(&mut w.beep, "beep");
                });
                ui.end_row();
                ui.label("Close by itself");
                ui.add_enabled_ui(w.buttons == WarnButtons::Ok, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut w.close_after_s).range(0..=600).suffix(" s"));
                        note(ui, "0 = stays until OK");
                    });
                });
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.small_button("Show it").on_hover_text("Try the screen out").clicked() {
                    show = Some(i);
                }
                if ui.small_button("Delete this screen").clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        c.warnings.remove(i);
        // Rules and macro steps pointing past it follow it; ones pointing at it lose it.
        rules_drop_warning(&mut c.rules, i);
        let fix = |steps: &mut Vec<MacroStep>| {
            steps.retain(|s| *s != MacroStep::Warn(i));
            for s in steps.iter_mut() {
                if let MacroStep::Warn(k) = s {
                    if *k > i {
                        *k -= 1;
                    }
                }
            }
        };
        for m in &mut c.macros {
            fix(&mut m.steps);
        }
        for s in [&mut c.before_fire, &mut c.after_cut, &mut c.job_end, &mut c.scribe_before, &mut c.scribe_after, &mut c.scribe_end, &mut c.marker_before, &mut c.marker_after, &mut c.marker_end] {
            fix(s);
        }
    }
    if ui.button("+ Add warning screen").clicked() {
        c.warnings.push(WarningScreen::default());
    }
    (show, cmd)
}

/// Every macro step list in the settings.
fn step_lists(c: &mut MachineConfig) -> Vec<&mut Vec<MacroStep>> {
    let mut v: Vec<&mut Vec<MacroStep>> = c.macros.iter_mut().map(|m| &mut m.steps).collect();
    v.extend([
        &mut c.before_fire,
        &mut c.after_cut,
        &mut c.job_end,
        &mut c.scribe_before,
        &mut c.scribe_after,
        &mut c.scribe_end,
        &mut c.marker_before,
        &mut c.marker_after,
        &mut c.marker_end,
    ]);
    v
}

/// How many rule conditions / actions and macro steps use flag `i`.
fn flag_uses(c: &MachineConfig, i: usize) -> usize {
    use mp_core::config::{Cond, InSrc, Rule, RuleAction};
    fn cond(c: &Cond, i: usize) -> usize {
        match c {
            Cond::Var { n, .. } if *n == i => 1,
            Cond::Group { items, .. } => items.iter().map(|c| cond(c, i)).sum(),
            _ => 0,
        }
    }
    fn rules(rs: &[Rule], i: usize) -> usize {
        rs.iter()
            .map(|r| cond(&r.when, i) + r.actions.iter().filter(|a| matches!(a, RuleAction::SetVar { n, .. } if *n == i)).count() + rules(&r.children, i))
            .sum()
    }
    let mut c2 = c.clone();
    let steps: usize = step_lists(&mut c2)
        .iter()
        .map(|l| l.iter().filter(|s| matches!(s, MacroStep::SetVar(n, _) if *n == i) || matches!(s, MacroStep::If(InSrc::Var(n), _) if *n as usize == i)).count())
        .sum();
    rules(&c.rules, i) + steps
}

/// Flag `i` was deleted: macro steps on it go, later flags move down.
fn macros_drop_var(c: &mut MachineConfig, i: usize) {
    use mp_core::config::InSrc;
    for l in step_lists(c) {
        l.retain(|s| !matches!(s, MacroStep::SetVar(n, _) if *n == i));
        for s in l.iter_mut() {
            match s {
                MacroStep::SetVar(n, _) if *n > i => *n -= 1,
                MacroStep::If(InSrc::Var(n), _) if *n as usize == i => *s = MacroStep::If(InSrc::default(), true),
                MacroStep::If(InSrc::Var(n), _) if *n as usize > i => *n -= 1,
                _ => {}
            }
        }
    }
}

/// Flag `i` was deleted: conditions / actions on it go, later ones follow.
fn rules_drop_var(rules: &mut [mp_core::config::Rule], i: usize) {
    use mp_core::config::{Cond, RuleAction};
    fn cond(c: &mut Cond, i: usize) -> bool {
        match c {
            Cond::Var { n, .. } if *n == i => return false,
            Cond::Var { n, .. } if *n > i => *n -= 1,
            Cond::Group { items, .. } => items.retain_mut(|c| cond(c, i)),
            _ => {}
        }
        true
    }
    for r in rules {
        cond(&mut r.when, i);
        r.actions.retain(|a| !matches!(a, RuleAction::SetVar { n, .. } if *n == i));
        for a in &mut r.actions {
            if let RuleAction::SetVar { n, .. } = a {
                if *n > i {
                    *n -= 1;
                }
            }
        }
        rules_drop_var(&mut r.children, i);
    }
}
fn input_label(m: InputMode, macros: &[Macro]) -> String {
    match m {
        InputMode::Macro(i) => format!("Macro: {}", macros.get(i).map(|m| m.name.as_str()).unwrap_or("(deleted)")),
        m => m.label().to_string(),
    }
}

fn io(ui: &mut egui::Ui, c: &mut MachineConfig, st: &MachineState) -> Option<Ask> {
    let mut ask = None;
    let exp = c.expander.clone();
    let sl = StepLists { exp: exp.clone(), warns: c.warnings.iter().map(|w| w.title.clone()).collect(), vars: c.vars.iter().map(|v| v.name.clone()).collect() };
    let idle = st.run == RunState::Idle;
    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        section(ui, "Outputs");
        let out_tip = "Plasma on/off: switched by the cut sequence (the torch is always OUT1).\n\
                       On during work: on for the whole job.\n\
                       Scriber: on while scribe layers and scribed small holes are drawn.\n\
                       Marker: on while marker layers are drawn.\n\
                       Air solenoid: on at the start of a job, off a set time after it ends (below).\n\
                       Manual only / Not used: never switched by jobs (the I/O card can still switch it).";
        egui::Grid::new("outs").num_columns(2).show(ui, |ui| {
            let fx = c.functions.clone();
            for (name, v) in [("OUT1", &mut c.io.out1), ("OUT2", &mut c.io.out2)] {
                lbl(ui, name, out_tip);
                egui::ComboBox::from_id_salt(name).selected_text(v.label()).show_ui(ui, |ui| {
                    let cur = *v;
                    for m in OutputMode::ALL.into_iter().filter(|m| m.fitted(&fx) || cur == *m) {
                        ui.selectable_value(v, m, m.label());
                    }
                });
                ui.end_row();
            }

        });
        if let Some(t) = st.air_off_in {
            ui.label(RichText::new(format!("Air goes off in {t:.0} s")).small().color(theme::ACCENT()));
        }

        section(ui, "General inputs");
        egui::Grid::new("ins").num_columns(2).show(ui, |ui| {
            let macros = c.macros.clone();
            let fx = c.functions.clone();
            for (name, v) in [("Input 1", &mut c.io.in1), ("Input 2", &mut c.io.in2)] {
                lbl(
                    ui,
                    name,
                    "What a button on this input does when pressed:\n\
                     Start: start the loaded job (or resume a paused one).\n\
                     Pause / resume, Start / pause: toggle.\n\
                     STOP: like Esc.\n\
                     Torch / Scriber / Marker on (hold button): fires the torch (or that output) while the button is held, off when let go (only when idle).\n\
                     Macro: run it (only when idle).\n\
                     ARC OK: the plasma source's arc-OK signal (used by \"Wait for ARC OK\", Input 2).",
                );
                egui::ComboBox::from_id_salt(name).width(170.0).selected_text(input_label(*v, &macros)).show_ui(ui, |ui| {
                    let cur = *v;
                    for m in InputMode::ALL.into_iter().filter(|m| m.fitted(&fx) || cur == *m) {
                        ui.selectable_value(v, m, m.label());
                    }
                    for (i, mac) in macros.iter().enumerate() {
                        ui.selectable_value(v, InputMode::Macro(i), format!("Macro: {}", mac.name));
                    }
                });
                ui.end_row();
            }
        });

        section(ui, "Safety inputs");
        ui.checkbox(&mut c.io.use_estop, "E-STOP input stops everything").on_hover_text(
            "When the E-STOP input closes: torch off, motion brakes, the job ends, and a big E-STOP warning stays up. \
             Nothing moves until the button is released and you press Unlock. \
             PlasmLogic reads inputs about 30 times a second while moving, so wire the real E-stop to cut power too.",
        );
        ui.checkbox(&mut c.io.use_collision, "Collision input pauses the job").on_hover_text(
            "When the Collision input (torch breakaway) closes: a running job pauses (torch off, brake) so you can fix the torch and Resume; \
             a jog or move stops.",
        );
        ui.add_enabled_ui(c.home_switches, |ui| {
            ui.checkbox(&mut c.io.home_limits, "Home Z switch is a limit switch").on_hover_text(
                "The Home Z switch closing while not homing stops everything (torch off, brake). The Home X / Y switches \
                 always act as the limit switches on the home side (Limits tab). Needs \"Homing switches fitted\" (Machine tab).",
            );
        });
        ui.checkbox(&mut c.io.arc_loss_pause, "Lost arc pauses the job").on_hover_text(
            "Needs Input 1 or 2 set to \"ARC OK\" (wired to the plasma's arc-OK / transfer signal). If ARC OK drops for about 0.1 s \
             while the torch is cutting, the job pauses (torch off, brake). Resume re-pierces where it stopped.",
        );


        section(ui, "Macros");
        note(ui, "Run them here, from a general input, or with the Macro buttons in the Jog card. Heights are work Z (plate = 0).");
        let mut remove = None;
        for (i, m) in c.macros.iter_mut().enumerate() {
            egui::Frame::new().fill(theme::CARD()).corner_radius(egui::CornerRadius::same(6)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}", i + 1)).strong().color(theme::ACCENT()));
                    ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(200.0)).on_hover_text("Name shown on buttons and in the input list");
                    if ui
                        .add_enabled(idle && !m.steps.is_empty(), egui::Button::new("▶ Run"))
                        .on_hover_text("Run this macro now (as edited here, even before Save)")
                        .clicked()
                    {
                        ask = Some(Ask::RunSteps(m.name.clone(), m.steps.clone()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Delete").on_hover_text("Delete this macro").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                steps_editor(ui, &format!("macro{i}"), &mut m.steps, &sl);
            });
            ui.add_space(4.0);
        }
        if let Some(i) = remove {
            c.macros.remove(i);
            // Inputs pointing at later macros follow them.
            for v in [&mut c.io.in1, &mut c.io.in2] {
                if let InputMode::Macro(k) = *v {
                    *v = if k == i { InputMode::Unused } else if k > i { InputMode::Macro(k - 1) } else { *v };
                }
            }
            // So do gamepad buttons; ones running the deleted macro go.
            for binds in [&mut c.gamepad.xinput, &mut c.gamepad.generic] {
                binds.retain(|b| b.action != mp_core::config::PadAction::Macro(i));
                for b in binds.iter_mut() {
                    if let mp_core::config::PadAction::Macro(k) = b.action {
                        if k > i {
                            b.action = mp_core::config::PadAction::Macro(k - 1);
                        }
                    }
                }
            }
        }
        if ui.button("+ New macro").on_hover_text("Add a macro").clicked() {
            c.macros.push(Macro::default());
        }

        let ui = &mut cols[1];
        section(ui, "Before firing the torch");
        note(ui, "Run at pierce height for every pierce, just before the torch switches on.");
        steps_editor(ui, "before", &mut c.before_fire, &sl);
        section(ui, "After each cut");
        note(ui, "Run right after the torch switches off at the end of every contour (e.g. lift Z, wait).");
        steps_editor(ui, "after", &mut c.after_cut, &sl);
        section(ui, "When the job is finished");
        note(
            ui,
            "Run once after the last cut, from where the torch ended (e.g. Z to top, then Go to a park spot so you can unload). \
             Not run when the job is stopped.",
        );
        steps_editor(ui, "finish", &mut c.job_end, &sl);

        if c.functions.scriber_enabled {
        section(ui, "Before scribing");
        note(
            ui,
            "Run at scriber height for every mark (scribe layers, scribed holes), just before the scriber output switches on. \
             Scribe marks are done first, then the marker, then the plasma cuts.",
        );
        steps_editor(ui, "scribe_before", &mut c.scribe_before, &sl);
        section(ui, "After each scribe");
        note(ui, "Run right after the scriber output switches off at the end of every mark (e.g. wait for it to lift).");
        steps_editor(ui, "scribe_after", &mut c.scribe_after, &sl);
        section(ui, "When scribing is finished");
        note(ui, "Run once after the last mark, before the first plasma cut (e.g. Z to top, wait, retract the scriber).");
        steps_editor(ui, "scribe_end", &mut c.scribe_end, &sl);
        }
        if c.functions.marker_enabled {
        section(ui, "Before marking");
        note(ui, "Run at marker height for every marker path, just before the marker output switches on.");
        steps_editor(ui, "marker_before", &mut c.marker_before, &sl);
        section(ui, "After each marker path");
        note(ui, "Run right after the marker output switches off (e.g. wait for it to lift).");
        steps_editor(ui, "marker_after", &mut c.marker_after, &sl);
        section(ui, "When marking is finished");
        note(ui, "Run once after the last marker path, before the first plasma cut.");
        steps_editor(ui, "marker_end", &mut c.marker_end, &sl);
        }
    });

    ask
}

/// An input picker for a limit switch / backup; `none` names the empty choice.
fn opt_src_combo(ui: &mut egui::Ui, id: (&str, usize), src: &mut Option<mp_core::config::InSrc>, exp: &mp_core::config::ExpanderConfig, none: &str) {
    use mp_core::config::InSrc;
    let sel = src.map_or(none.to_string(), |s| s.label(exp));
    egui::ComboBox::from_id_salt(id).width(190.0).selected_text(sel).show_ui(ui, |ui| {
        ui.selectable_value(src, None, none);
        for s in InSrc::all(exp) {
            ui.selectable_value(src, Some(s), s.label(exp));
        }
    });
}

/// Electronics, under Inputs: the limit switch at each end of X and Y (and
/// the second Y motor's side). The home switches already count as the
/// limit switches on the home side.
fn limit_switches(ui: &mut egui::Ui, c: &mut MachineConfig, st: &MachineState) {
    use mp_core::config::{InSrc, LIMIT_ENDS};
    let exp = c.expander.clone();
    section(ui, "Limit switches");
    note(ui, "A switch closing stops the machine; it won't go further onto it. Home switches already count on their side.");
    let dual = c.homing.dual_y;
    egui::Grid::new("limits").num_columns(3).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
        for (k, name) in LIMIT_ENDS.iter().enumerate() {
            if k >= 4 && !dual {
                continue;
            }
            let home = c.home_limit_input(k);
            ui.label(if k >= 4 { format!("{name} (2nd Y)") } else { name.to_string() });
            let none = match home {
                Some(InSrc::Controller(i)) => format!("{} (home)", mp_core::config::INPUT_NAMES.get(i as usize).copied().unwrap_or("switch")),
                _ => "none".to_string(),
            };
            let mut e = c.limits.ends[k];
            opt_src_combo(ui, ("lim_main", k), &mut e.main, &exp, &none);
            e.backup = None;
            c.limits.ends[k] = e;
            let (txt, col) = if c.limit_inputs(k).is_empty() {
                ("–", theme::MUTED())
            } else if st.limits[k] {
                ("CLOSED", theme::DANGER())
            } else {
                ("open", theme::OK())
            };
            ui.label(RichText::new(txt).small().strong().color(col)).on_hover_text("As the machine reads it now (after Save)");
            ui.end_row();
        }
    });
    ui.label(
        RichText::new(format!("Bed size {:.0} × {:.0} mm – set and found on the Machine tab", c.x.soft_max - c.x.soft_min, c.y.soft_max - c.y.soft_min))
            .small()
            .color(theme::MUTED()),
    );
}

/// Machine tab: the bed size (soft limits), finding it between the limit
/// switches, and making it start at 0.
fn bed_size(ui: &mut egui::Ui, d: &mut Draft, st: &MachineState) -> Option<Ask> {
    let mut ask = None;
    let c = &mut d.cfg;
    section(ui, "Bed size");
    let (bw, bh) = (c.x.soft_max - c.x.soft_min, c.y.soft_max - c.y.soft_min);
    ui.label(RichText::new(format!("{bw:.0} × {bh:.0} mm   (X {:.0} … {:.0}, Y {:.0} … {:.0})", c.x.soft_min, c.x.soft_max, c.y.soft_min, c.y.soft_max)).strong());
    note(
        ui,
        "The soft limits are the bed. They count once an axis is homed. Homing puts the home switch the back-off (Homing) \
         outside the bed, so the machine stops at the edge of the bed, just short of the switch.",
    );
    if c.x.soft_min.abs() > 0.01 || c.y.soft_min.abs() > 0.01 {
        ui.horizontal(|ui| {
            ui.label(RichText::new("The bed doesn't start at 0, so positions can read negative.").color(theme::WARN()));
            let homed = st.homed_axes[0] && st.homed_axes[1];
            if ui
                .add_enabled(homed && st.run == RunState::Idle, egui::Button::new("Start the bed at 0"))
                .on_hover_text("Moves the bed to X 0 … width, Y 0 … depth. The machine doesn't move; positions, the work origin and park positions move with it.")
                .on_disabled_hover_text("Home X and Y first")
                .clicked()
            {
                ask = Some(Ask::Shift(-c.x.soft_min, -c.y.soft_min));
            }
        });
    }
    let dual = c.homing.dual_y;
    let both = |lo: usize| {
        let has = |k: usize| !c.limit_inputs(k).is_empty() || (dual && k >= 2 && !c.limit_inputs(k + 2).is_empty());
        has(lo) && has(lo + 1)
    };
    let (bx, by) = (both(0), both(2));
    let unsaved = c.limits != d.base.limits || c.homing != d.base.homing;
    let homed = st.homed_axes[0] && st.homed_axes[1];
    ui.horizontal(|ui| {
        let can = !unsaved && homed && !st.measuring && st.run == RunState::Idle && (bx || by);
        if ui
            .add_enabled(can, egui::Button::new(if st.measuring { "Finding…" } else { "Find max bed size" }))
            .on_hover_text(
                "THE MACHINE MOVES: it drives to the switch at each end of X and Y at the homing speed, notes where each one \
                 closes and backs off until it opens. The bed found keeps the homing back-off inside each switch and starts at 0. \
                 Clear the table and keep a hand on E-STOP; STOP cancels.",
            )
            .clicked()
        {
            ask = Some(Ask::Cmd(Cmd::MeasureTravel));
        }
        if unsaved {
            note(ui, "Save first");
        } else if !homed {
            note(ui, "Home X and Y first");
        } else if !(bx && by) {
            let missing: Vec<&str> = [(bx, "X"), (by, "Y")].iter().filter(|(b, _)| !b).map(|(_, n)| *n).collect();
            note(ui, &format!("{} needs a limit switch at both ends (Electronics).", missing.join(" and ")));
        }
    });
    ask
}
fn software(ui: &mut egui::Ui, c: &mut MachineConfig, gate: &mut AdvGate) {
    ui.horizontal(|ui| {
        let tex = ui.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(egui::Id::NULL.with("logo_tex"))).unwrap_or_else(|| {
            let img = egui::ColorImage::from_rgba_unmultiplied([128, 128], &super::logo::rgba(128));
            let t = ui.ctx().load_texture("logo", img, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("logo_tex"), t.clone()));
            t
        });
        ui.add(egui::Image::new(&tex).fit_to_exact_size(Vec2::splat(56.0)));
        ui.vertical(|ui| {
            ui.label(RichText::new("PlasmLogic").font(super::theme::bold(20.0)));
            ui.label(RichText::new(format!("build {}", crate::crash::BUILD)).color(theme::MUTED()));
            ui.label(RichText::new("Travis Duane").color(theme::MUTED()));
        });
    });
    let mut adv = c.ui.advanced && !gate.locked;
    if ui
        .checkbox(&mut adv, RichText::new("Advanced settings").strong())
        .on_hover_text(
            "Shows every settings tab: electronics, machine, inputs and outputs, logic, limits, F-keys and more. Leave it off so nobody \
             changes how the machine is set up by mistake. Save to keep the choice.",
        )
        .changed()
    {
        if adv && gate.locked {
            gate.asking = Some((String::new(), false));
        } else {
            c.ui.advanced = adv;
        }
    }
    // Password asked here, only to get into the advanced settings.
    let mut unlock = false;
    let mut cancel = false;
    if let Some((text, wrong)) = &mut gate.asking {
        ui.horizontal(|ui| {
            ui.label("Password");
            let r = ui.add(egui::TextEdit::singleline(text).password(true).desired_width(160.0));
            if !r.has_focus() && !*wrong {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("OK").clicked() || enter {
                if text.as_str() == c.settings_password {
                    unlock = true;
                } else {
                    *wrong = true;
                    text.clear();
                }
            }
            cancel = ui.button("Cancel").clicked();
        });
        if *wrong {
            ui.label(RichText::new("Wrong password").color(theme::DANGER()));
        }
    }
    if cancel {
        gate.asking = None;
    }
    if unlock {
        gate.locked = false;
        gate.asking = None;
        c.ui.advanced = true;
    }
    let adv = c.ui.advanced && !gate.locked;
    if adv {
        ui.checkbox(&mut c.ui.edit_layout, "Edit layout").on_hover_text(
            "Move the side cards (drag their bar, or ▲ ▼ ⇄ ✕), add cards and make your own button cards. Turn it off again to lock the layout.",
        );
        ui.checkbox(&mut c.ui.debug, "Debug").on_hover_text(
            "Shows the Debug window: raw controller inputs and flags, step counters, limits, the expander, flags and the log. For finding wiring and setup problems.",
        );
        if ui.small_button("Standard layout").on_hover_text("Put the side cards back as they came (your button cards are kept)").clicked() {
            c.ui.left_cards.clear();
            c.ui.right_cards.clear();
        }
        ui.horizontal(|ui| {
            lbl(ui, "Settings password", "Asked before the advanced settings open (the everyday tabs stay open). Leave it empty for no password. Forgotten: delete the settings_password line in machine.toml.");
            ui.add(egui::TextEdit::singleline(&mut c.settings_password).password(true).desired_width(160.0).hint_text("none"));
            if !c.settings_password.is_empty() && ui.small_button("Remove").clicked() {
                c.settings_password.clear();
            }
        });
    }
    section(ui, "Display");
    ui.horizontal(|ui| {
        lbl(ui, "Theme", "Colours of the program. Click one to preview; Save keeps it, Cancel goes back.");
        for t in theme::THEMES {
            let on = c.theme == t.name || (t.name == theme::THEMES[0].name && !theme::THEMES.iter().any(|x| x.name == c.theme));
            // A swatch of the theme's background + accent in front of its name.
            let r = ui.selectable_label(on, format!("    {}", t.name));
            let sw = egui::Rect::from_center_size(r.rect.left_center() + Vec2::new(14.0, 0.0), Vec2::new(16.0, 12.0));
            ui.painter().rect_filled(sw, 2.0, t.panel);
            ui.painter().rect_filled(sw.shrink2(Vec2::new(4.0, 3.0)), 1.0, t.accent);
            if r.clicked() {
                c.theme = t.name.to_string();
                theme::apply(ui.ctx(), t.name); // preview; Cancel undoes it
            }
        }
    });
    ui.checkbox(&mut c.imperial_display, "Imperial units (inches) in the DRO").on_hover_text("Show positions and sizes in inches. Settings stay in mm.");
    ui.horizontal(|ui| {
        lbl(ui, "Language", "Only English for now.");
        egui::ComboBox::from_id_salt("lang").selected_text(c.language.clone()).show_ui(ui, |ui| {
            for l in super::i18n::LANGS {
                ui.selectable_value(&mut c.language, l.to_string(), l);
            }
        });
    });
    section(ui, "Connection");
    ui.checkbox(&mut c.auto_connect, "Connect to the controller on start-up")
        .on_hover_text("Look for the controller every few seconds while in simulation (e.g. once MyPlasmCNC.exe is closed).");
    if !adv {
        return;
    }
    section(ui, "Testing");
    egui::Frame::new()
        .fill(theme::DANGER().gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, theme::DANGER().gamma_multiply(0.6)))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.checkbox(&mut c.allow_hw_motion, RichText::new("Allow motion and outputs on the real controller").strong())
                .on_hover_text("Off: connect and watch positions and inputs, but nothing moves or switches on the machine.");
            ui.label(
                RichText::new(
                    "Used while testing the machine: limits, home switches, inputs. Off: connect and watch them without \
                     anything moving or switching on (jogs and jobs then run in the simulator only).",
                )
                .small(),
            );
        });
}

/// A key binding: "Ctrl+Shift+8", "Space", "Ctrl" (modifiers alone too).
fn combo_parse(s: &str) -> (bool, bool, bool, Option<egui::Key>) {
    let mut c = (false, false, false, None);
    for p in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match p {
            "Ctrl" => c.0 = true,
            "Alt" => c.1 = true,
            "Shift" => c.2 = true,
            k => c.3 = egui::Key::from_name(k),
        }
    }
    c
}

fn combo_name(c: (bool, bool, bool, Option<egui::Key>)) -> String {
    let mut v: Vec<&str> = vec![];
    if c.0 {
        v.push("Ctrl");
    }
    if c.1 {
        v.push("Alt");
    }
    if c.2 {
        v.push("Shift");
    }
    if let Some(k) = c.3 {
        v.push(k.name());
    }
    v.join("+")
}

/// How a binding reads on a button.
fn combo_label(s: &str) -> String {
    let c = combo_parse(s);
    let mut v: Vec<String> = vec![];
    if c.0 {
        v.push("Ctrl".into());
    }
    if c.1 {
        v.push("Alt".into());
    }
    if c.2 {
        v.push("Shift".into());
    }
    if let Some(k) = c.3 {
        v.push(k.symbol_or_name().into());
    }
    if v.is_empty() {
        s.to_string()
    } else {
        v.join(" + ")
    }
}

/// The binding is held now, with exactly its modifiers.
pub(super) fn combo_down(i: &egui::InputState, s: &str) -> bool {
    let (ctrl, alt, shift, key) = combo_parse(s);
    if !ctrl && !alt && !shift && key.is_none() {
        return false;
    }
    let m = i.modifiers;
    (m.ctrl || m.command) == ctrl && m.alt == alt && m.shift == shift && key.is_none_or(|k| i.key_down(k))
}

/// Settings → Controllers → Keyboard: keys for jogging and the torch.
fn keys_page(ui: &mut egui::Ui, c: &mut MachineConfig, listen: &mut Option<mp_core::config::KeyAction>, cap: &mut (bool, bool, bool, Option<egui::Key>)) {
    use mp_core::config::{KeyAction, KeyBind};
    section(ui, "Keyboard");
    note(
        ui,
        "Keys that jog and fire the torch in the main window. Click +, press the key or keys (Ctrl, Alt, Shift and combinations \
         like Ctrl+8 work too), then let go: it is set when you let go. Each key does one thing. Numpad digits count as the \
         digit keys (Num Lock on).",
    );
    // Keys held while a row listens: set once everything is let go.
    if let Some(a) = *listen {
        let (m, down, esc) = ui.input(|i| (i.modifiers, i.keys_down.iter().copied().find(|k| *k != egui::Key::Escape), i.key_pressed(egui::Key::Escape)));
        if esc && !m.any() && cap.3.is_none() {
            *listen = None;
            *cap = (false, false, false, None);
        } else {
            cap.0 |= m.ctrl || m.command;
            cap.1 |= m.alt;
            cap.2 |= m.shift;
            if cap.3.is_none() {
                cap.3 = down;
            }
            let held = m.any() || down.is_some();
            if !held && (cap.0 || cap.1 || cap.2 || cap.3.is_some()) {
                let name = combo_name(*cap);
                c.keys.retain(|b| b.key != name);
                c.keys.push(KeyBind { action: a, key: name });
                *listen = None;
                *cap = (false, false, false, None);
            } else {
                ui.ctx().request_repaint();
            }
        }
    }
    egui::Grid::new("keys").num_columns(2).spacing([16.0, 6.0]).striped(true).show(ui, |ui| {
        for a in KeyAction::ALL {
            ui.label(a.label());
            ui.horizontal(|ui| {
                let mut drop = None;
                for (i, b) in c.keys.iter().enumerate().filter(|(_, b)| b.action == a) {
                    if ui.button(format!("{}  ✕", combo_label(&b.key))).on_hover_text("Click to remove this key").clicked() {
                        drop = Some(i);
                    }
                }
                if let Some(i) = drop {
                    c.keys.remove(i);
                }
                let listening = *listen == Some(a);
                let text = if !listening {
                    "+".to_string()
                } else if cap.0 || cap.1 || cap.2 || cap.3.is_some() {
                    format!("{} … let go to set", combo_label(&combo_name(*cap)))
                } else {
                    "press the key(s)… (Esc = cancel)".to_string()
                };
                let r = ui.selectable_label(listening, text).on_hover_text("Add a key");
                if listening {
                    // Space / Enter would press the button again instead of being the key.
                    r.surrender_focus();
                }
                if r.clicked() && !(listening && ui.input(|i| i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Enter))) {
                    *listen = if listening { None } else { Some(a) };
                    *cap = (false, false, false, None);
                }
                if a == KeyAction::TorchHold && !c.keys.iter().any(|b| b.action == a) {
                    ui.label(RichText::new("none (fires the torch while held, idle only)").small().color(theme::MUTED()));
                }
            });
            ui.end_row();
        }
    });
    if ui.small_button("Standard keys").on_hover_text("Arrows for X / Y, Page Up / Down for Z, no torch key").clicked() {
        c.keys = KeyBind::defaults();
    }
}
/// Divider as shown: 50:1, and 1:1 is the RAW terminal.
/// Pick one of the controller's inputs.
fn input_pick(ui: &mut egui::Ui, id: &str, v: &mut usize) {
    let names = mp_core::config::INPUT_NAMES;
    egui::ComboBox::from_id_salt(id).selected_text(names.get(*v).copied().unwrap_or("?")).show_ui(ui, |ui| {
        for (i, n) in names.iter().enumerate() {
            ui.selectable_value(v, i, *n);
        }
    });
}

fn div_label(d: f64) -> String {
    if d <= 1.0 { "1:1 (RAW)".into() } else { format!("{d}:1") }
}

/// Functions tab: "Height map" (the probe grid and following it).
fn height_map_settings(ui: &mut egui::Ui, c: &mut MachineConfig) {
    use mp_core::heightmap::{MapArea, MapSense};
    section(ui, "Height map (beta)");
    let h = &mut c.height_map;
    ui.checkbox(&mut h.enabled, "Use the height map").on_hover_text("Adds the Map button and the Height map card. Off: jobs don't follow a map.");
    ui.label(RichText::new("Beta. It doesn't allow for the metal warping while it is cut: you may need to step Z by hand (Page Up / Page Down) to keep the cut height.").small().color(theme::WARN()));
    if !h.enabled {
        return;
    }
    egui::Grid::new("hmap_set").num_columns(2).spacing(Vec2::new(18.0, 6.0)).show(ui, |ui| {
        lbl(ui, "Touch with", "Ohmic: the torch shield touching the plate closes a circuit (found right at the plate). Floating head: the torch holder is pushed up onto a switch (the switch correction is added). Starts as set for cutting above.");
        if h.sense == MapSense::Machine {
            h.sense = if c.sensing.floating_switch { MapSense::Floating } else { MapSense::Ohmic };
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut h.sense, MapSense::Ohmic, "Ohmic");
            ui.selectable_value(&mut h.sense, MapSense::Floating, "Floating head");
            ui.selectable_value(&mut h.sense, MapSense::External, "External probe")
                .on_hover_text(format!("The probe on {} (height sensing above)", mp_core::config::INPUT_NAMES.get(c.sensing.ext_input).copied().unwrap_or("?")));
        });
        ui.end_row();
        lbl(ui, "Area", "Job: one grid over all the cuts. Each part: a grid on every part.");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut h.area, MapArea::Job, "Job");
            ui.selectable_value(&mut h.area, MapArea::Parts, "Each part");
        });
        ui.end_row();
        lbl(ui, "Edge gap", "Points stay this far in from the edge of the area.");
        ui.add(egui::DragValue::new(&mut h.edge).range(0.0..=100.0).speed(0.5).suffix(" mm"));
        ui.end_row();
        lbl(ui, "Touches a point", "Touches at each point in all (1 = one touch), averaged. Each one after the first lifts by Second touch: lift and must agree with the first.");
        ui.add(egui::DragValue::new(&mut h.touches).range(1..=5));
        ui.end_row();
        lbl(ui, "Retries", "A failed touch is tried again this many times before it pauses with a warning.");
        ui.add(egui::DragValue::new(&mut h.retries).range(0..=5));
        ui.end_row();
        lbl(ui, "Retract between points", "Z goes this far above the plate just found before moving to the next point.");
        ui.add(egui::DragValue::new(&mut h.retract).range(0.5..=50.0).speed(0.1).suffix(" mm"));
        ui.end_row();
        lbl(ui, "Touch reach", "A path may be cut only within this distance of the touched points. Further out, the job won't start.");
        ui.add(egui::DragValue::new(&mut h.reach).range(1.0..=500.0).speed(0.5).suffix(" mm"));
        ui.end_row();
    });
    ui.checkbox(&mut h.follow, "Follow while cutting");
    if c.functions.scriber_enabled {
        ui.checkbox(&mut h.scribe_follow, "Scriber follows it");
    }
    if c.functions.marker_enabled {
        ui.checkbox(&mut h.marker_follow, "Marker pen follows it");
    }
    ui.checkbox(&mut h.show, "Show the points on the sheet");
}