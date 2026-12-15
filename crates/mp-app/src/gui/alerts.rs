//! Things that must not be missed: the E-STOP lock, the "homing switches are
//! off" question, and worker messages that explain why a button did nothing.

use super::{theme, App};
use crate::machine::{Cmd, RunState};
use eframe::egui::{self, Color32, RichText, Vec2};

/// Log lines from the machine worker that also pop up as a toast.
const TOAST_PREFIXES: &[&str] = &["Not started", "Not resumed", "Pausing:", "Stopping:", "Paused by", "Stopped by", "Blocked", "Homing failed", "Homing:", "Homing needs", "Homed ", "Unlock", "Collision", "Material probe", "Arc lost", "Jog check"];

impl App {
    /// Built-in warnings from the machine (the arc went out, no arc…):
    /// a window with OK, and a beep.
    pub(super) fn notice_window(&mut self, ctx: &egui::Context) {
        if self.st.notice_seq != self.notice_seen {
            self.notice_seen = self.st.notice_seq;
            if self.notice_seen > 0 {
                self.notice_open = Some(self.st.notice.clone());
                beep();
            }
        }
        let Some((title, text)) = self.notice_open.clone() else { return };
        let mut close = false;
        egui::Window::new(RichText::new(&title).strong().color(theme::WARN()))
            .id(egui::Id::NULL.with("machine_notice"))
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -60.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(&text).size(15.0));
                ui.add_space(8.0);
                if theme::big_button(ui, "OK", theme::WARN(), true, Vec2::new(100.0, 32.0)).clicked() {
                    close = true;
                }
            });
        if close {
            self.notice_open = None;
        }
    }

    /// RESUME (button, space, gamepad): paused mid-cut, ask where to carry on.
    pub(super) fn resume(&mut self) {
        self.flash("start");
        if self.st.paused_cut {
            self.resume_ask = true;
        } else {
            self.machine.send(Cmd::Resume);
        }
    }

    pub(super) fn resume_window(&mut self, ctx: &egui::Context) {
        if !self.resume_ask {
            return;
        }
        if self.st.run != RunState::Paused {
            self.resume_ask = false;
            return;
        }
        let mut pick = None;
        egui::Window::new(RichText::new("Paused in the middle of a cut").strong())
            .id(egui::Id::NULL.with("resume_ask"))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -60.0])
            .show(ctx, |ui| {
                ui.label("Carry on from here or start the path again?");
                ui.add_space(8.0);
                let sz = Vec2::new(190.0, 44.0);
                ui.horizontal(|ui| {
                    if theme::big_button(ui, "From here", theme::OK(), true, sz)
                        .on_hover_text("Lift, re-probe, pierce here and carry on")
                        .clicked()
                    {
                        pick = Some(Some(false));
                    }
                    if theme::big_button(ui, "Start the path again", theme::ACCENT(), true, sz)
                        .on_hover_text("Back to the start of this path and cut it again")
                        .clicked()
                    {
                        pick = Some(Some(true));
                    }
                });
                ui.label(RichText::new("From here re-probes before the pierce.").small().color(theme::MUTED()));
                if ui.button("Cancel").clicked() {
                    pick = Some(None);
                }
            });
        if let Some(p) = pick {
            self.resume_ask = false;
            match p {
                Some(true) => self.machine.send(Cmd::ResumePathStart),
                Some(false) => self.machine.send(Cmd::Resume),
                None => {}
            }
        }
    }

    pub(super) fn alerts(&mut self, ctx: &egui::Context) {
        // A worker message explaining a refused or failed action.
        let last = self.st.log.back().cloned();
        if last != self.last_log_seen {
            if let Some(l) = &last {
                // Lines start with a "[time]  " stamp.
                let t = l.split_once("]  ").map_or(l.as_str(), |(_, t)| t);
                let text = TOAST_PREFIXES.iter().any(|p| t.starts_with(p)).then_some(t);
                if let Some(t) = text {
                    let t = t.to_string();
                    self.toast(t);
                }
            }
            self.last_log_seen = last;
        }

        if self.st.estop && self.settings.is_some() {
            // Settings open over the lock (e.g. to fix the E-STOP switch
            // type): a red bar instead, motion stays blocked.
            egui::Area::new(egui::Id::NULL.with("estop-bar")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, [0.0, 6.0]).show(ctx, |ui| {
                egui::Frame::new().fill(Color32::from_rgb(140, 14, 14)).corner_radius(egui::CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(16, 6)).show(ui, |ui| {
                    ui.label(RichText::new("E-STOP – motion blocked. Close Settings to unlock.").strong().color(Color32::WHITE));
                });
            });
        } else if self.st.estop {
            self.estop_overlay(ctx);
        } else if let Some(axes) = self.ask_switches.clone() {
            self.switches_dialog(ctx, &axes);
        }
        self.warning_screens(ctx);
        self.area_window(ctx);
    }

    /// Start pressed with paths a head can't reach: start anyway or not.
    fn area_window(&mut self, ctx: &egui::Context) {
        let Some(bad) = self.area_ask.clone() else { return };
        let list = if bad.len() > 12 {
            format!("{} … ({} paths)", bad[..12].iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "), bad.len())
        } else {
            bad.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
        };
        let mut pick = None;
        egui::Window::new(RichText::new("Outside the work area").strong().color(theme::WARN()))
            .id(egui::Id::NULL.with("area_ask"))
            .collapsible(false)
            .resizable(false)
            .default_width(400.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -60.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Path {list} goes outside where its head can reach.")).size(15.0));
                ui.label(RichText::new("Move the job, or check the head offsets and soft limits.").small().color(theme::MUTED()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if theme::big_button(ui, "Cancel", theme::ACCENT(), true, Vec2::new(110.0, 32.0)).clicked() {
                        pick = Some(false);
                    }
                    if ui.add(egui::Button::new("Start anyway").min_size(Vec2::new(110.0, 32.0))).clicked() {
                        pick = Some(true);
                    }
                });
            });
        if let Some(go) = pick {
            self.area_ask = None;
            if go {
                self.area_checked = true;
                self.start_job();
            }
        }
    }

    /// Full-window red lock after an E-STOP until the user unlocks.
    fn estop_overlay(&mut self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let held = self.st.estop_input;
        let mut open_settings = false;
        egui::Area::new(egui::Id::unique("estop-dim")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            // Swallow clicks on everything underneath.
            let r = ui.allocate_rect(screen, egui::Sense::click_and_drag());
            ui.painter().rect_filled(r.rect, 0.0, Color32::from_black_alpha(170));
        });
        egui::Area::new(egui::Id::unique("estop-box"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgb(120, 12, 12))
                    .stroke(egui::Stroke::new(4.0, Color32::from_rgb(255, 70, 50)))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::symmetric(48, 30))
                    .show(ui, |ui| {
                        ui.set_width(520.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("⚠  E-STOP").size(64.0).strong().color(Color32::WHITE));
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Torch off, motion stopped, the job has ended.")
                                    .size(18.0)
                                    .color(Color32::from_rgb(255, 225, 220)),
                            );
                            ui.add_space(14.0);
                            let (msg, col) = if held {
                                ("The E-STOP button is still pressed. Fix the problem, then release it.", Color32::from_rgb(255, 210, 80))
                            } else {
                                ("E-STOP released. Check the machine and torch, then unlock.", Color32::from_rgb(170, 255, 170))
                            };
                            ui.label(RichText::new(msg).size(16.0).color(col));
                            ui.add_space(18.0);
                            let b = egui::Button::new(RichText::new("Unlock machine").size(20.0).strong().color(Color32::WHITE))
                                .fill(if held { Color32::from_gray(90) } else { theme::OK() })
                                .corner_radius(egui::CornerRadius::same(8))
                                .min_size(Vec2::new(240.0, 48.0));
                            let r = ui.add_enabled(!held, b).on_disabled_hover_text("Release the E-STOP button first");
                            if r.clicked() {
                                self.machine.send(Cmd::Unlock);
                            }
                            if held {
                                // Wrong switch type (NC / NO) reads as pressed for ever.
                                ui.add_space(10.0);
                                let nc = self.cfg.io.inputs_nc[3];
                                ui.label(
                                    RichText::new(format!("Not pressed? The E-STOP input is set to {}.", if nc { "NC (normally closed)" } else { "NO (normally open)" }))
                                        .color(Color32::from_rgb(255, 225, 220)),
                                );
                                ui.horizontal(|ui| {
                                    if ui.button(format!("Change it to {}", if nc { "NO" } else { "NC" })).clicked() {
                                        self.cfg.io.inputs_nc[3] = !nc;
                                        self.save_cfg();
                                        self.toast(format!("E-STOP input set to {}", if nc { "NO" } else { "NC" }));
                                    }
                                    if ui.button("Settings").clicked() {
                                        open_settings = true;
                                    }
                                });
                            }
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Positions are kept, but re-home if anything was knocked. Air (if fitted) turns off after its delay.")
                                    .small()
                                    .color(Color32::from_rgb(240, 200, 195)),
                            );
                        });
                    });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        if open_settings {
            self.open_settings();
        }
    }

    /// Home pressed on the real machine with "Homing switches fitted" off.
    fn switches_dialog(&mut self, ctx: &egui::Context, axes: &[mp_core::config::Axis]) {
        let names: String = axes.iter().map(|a| format!("{a:?}")).collect();
        let names = if names.is_empty() { "all".to_string() } else { names };
        let mut close = false;
        egui::Window::new("Homing switches are turned off")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label(
                    "Homing runs each axis toward its home switch until the switch closes. \
                     \"Homing switches fitted\" (Settings → Machine) is off, so PlasmLogic did not move anything.",
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Before turning it on, press each home switch by hand and check that its lamp lights in the \
                         Inputs card (Home X / Home Y / Home Z). An axis without a working switch would run until it \
                         reaches its full travel + 50 mm. Keep a hand near E-STOP the first time.",
                    )
                    .small()
                    .color(theme::MUTED()),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::big_button(ui, &format!("Turn on and home {names}"), theme::OK(), true, Vec2::new(200.0, 30.0)).clicked() {
                        self.cfg.home_switches = true;
                        if let Err(e) = self.cfg.save(&self.cfg_path) {
                            self.toast(format!("Could not save config: {e}"));
                        }
                        self.machine.send(Cmd::SetConfig(Box::new(self.cfg.clone())));
                        self.machine.send(Cmd::Home(axes.to_vec()));
                        close = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            self.ask_switches = None;
        }
    }
}

impl App {
    /// Custom warning screens (Settings → Logic) asked for by rules and
    /// macro steps: OK (or closing by itself after a while), or RUN / STOP
    /// for a paused job.
    fn warning_screens(&mut self, ctx: &egui::Context) {
        use mp_core::config::WarnButtons;
        let Some(&i) = self.warn_open.first() else {
            self.preview_warnings = None;
            self.warn_shown = None;
            return;
        };
        let list = self.preview_warnings.as_ref().unwrap_or(&self.cfg.warnings);
        let Some(w) = list.get(i).cloned() else {
            self.warn_open.remove(0);
            return;
        };
        let since = match self.warn_shown {
            Some((k, t)) if k == i => t,
            _ => {
                let t = std::time::Instant::now();
                self.warn_shown = Some((i, t));
                if w.beep {
                    beep();
                }
                t
            }
        };
        let ask = w.buttons == WarnButtons::RunStop;
        let (fill, edge, icon) = if w.danger {
            (Color32::from_rgb(110, 14, 14), Color32::from_rgb(255, 80, 60), "\u{26A0}")
        } else if w.info {
            (Color32::from_rgb(14, 44, 92), Color32::from_rgb(90, 160, 255), "\u{2139}")
        } else {
            (Color32::from_rgb(92, 64, 8), Color32::from_rgb(255, 190, 60), "\u{26A0}")
        };
        let left = (w.close_after_s > 0 && !ask).then(|| w.close_after_s as f64 - since.elapsed().as_secs_f64());
        let mut answer: Option<Option<bool>> = None; // Some(None) = OK, Some(Some(run))
        egui::Area::new(egui::Id::unique("warn-box"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, -40.0])
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(fill)
                    .stroke(egui::Stroke::new(3.0, edge))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(36, 24))
                    .show(ui, |ui| {
                        ui.set_width(460.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(format!("{icon}  {}", w.title)).size(30.0).strong().color(Color32::WHITE));
                            if !w.message.trim().is_empty() {
                                ui.add_space(8.0);
                                ui.label(RichText::new(&w.message).size(16.0).color(Color32::from_rgb(255, 235, 215)));
                            }
                            if w.show_material {
                                ui.add_space(10.0);
                                let p = &self.params;
                                ui.label(RichText::new(format!("Material: {}", p.name)).size(22.0).strong().color(Color32::WHITE));
                                ui.label(
                                    RichText::new(format!(
                                        "Cut {:.0} mm/min · cut height {:.2} · pierce {:.2} mm, {} ms · kerf {:.2} mm",
                                        p.cut_speed, p.cut_height, p.pierce_height, p.pierce_time_ms, self.cfg.kerf
                                    ))
                                    .size(14.0)
                                    .color(Color32::from_rgb(230, 230, 240)),
                                );
                            }
                            ui.add_space(16.0);
                            let btn = |text: &str, col: Color32| {
                                egui::Button::new(RichText::new(text).size(20.0).strong().color(Color32::WHITE))
                                    .fill(col)
                                    .corner_radius(egui::CornerRadius::same(8))
                                    .min_size(Vec2::new(160.0, 44.0))
                            };
                            if ask {
                                ui.horizontal(|ui| {
                                    ui.add_space((ui.available_width() - 340.0).max(0.0) / 2.0);
                                    if ui.add(btn("RUN", Color32::from_rgb(30, 140, 60))).on_hover_text("Settings are right: carry on").clicked() {
                                        answer = Some(Some(true));
                                    }
                                    ui.add_space(20.0);
                                    if ui.add(btn("STOP", Color32::from_rgb(180, 30, 30))).on_hover_text("Stop the job").clicked() {
                                        answer = Some(Some(false));
                                    }
                                });
                            } else if ui.add(btn("OK", edge.gamma_multiply(0.6))).clicked() {
                                answer = Some(None);
                            }
                            if let Some(s) = left {
                                ui.label(RichText::new(format!("closes in {:.0} s", s.max(0.0).ceil())).small().color(Color32::from_gray(220)));
                            }
                            if self.warn_open.len() > 1 {
                                ui.label(RichText::new(format!("{} more warning(s)", self.warn_open.len() - 1)).small().color(Color32::from_gray(220)));
                            }
                        });
                    });
            });
        if left.is_some_and(|s| s <= 0.0) {
            answer = Some(None);
        } else if left.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if let Some(a) = answer {
            self.warn_open.remove(0);
            self.warn_shown = None;
            match a {
                Some(true) if self.st.run == RunState::Paused => self.machine.send(Cmd::Resume),
                Some(false) if self.st.run != RunState::Idle => self.machine.send(Cmd::Stop),
                _ => {}
            }
        }
    }
}

/// The Windows "exclamation" sound.
fn beep() {
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(windows::Win32::UI::WindowsAndMessaging::MB_ICONEXCLAMATION);
    }
}