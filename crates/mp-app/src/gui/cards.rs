//! The side columns' cards: which cards, in what order, and your own button
//! cards. With "Edit layout" on (Settings → Software, advanced) each card has
//! a bar to drag it (or ▲ ▼ ⇄ ✕), and each column ends with "+ Add card".

use super::*;
use egui::{Align2, FontId, RichText, Stroke, Vec2};
use mp_core::config::{ButtonAction, ButtonCard, CardButton};

/// Built-in cards: id, name.
pub const BUILTIN: [(&str, &str); 9] = [
    ("dro", "Position"),
    ("jog", "Jog"),
    ("torch", "Torch height"),
    ("map", "Height map"),
    ("tools", "Tools"),
    ("io", "Inputs / outputs"),
    ("program", "Program"),
    ("material", "Material"),
    ("job", "Job / cut path / layers"),
];

const DEFAULT_LEFT: [&str; 6] = ["dro", "jog", "torch", "map", "tools", "io"];
const DEFAULT_RIGHT: [&str; 3] = ["program", "material", "job"];

fn button_key(id: u32) -> String {
    format!("buttons:{id}")
}

fn button_id(key: &str) -> Option<u32> {
    key.strip_prefix("buttons:")?.parse().ok()
}

/// What a card being dragged carries.
#[derive(Clone)]
struct Dragged(String);

impl App {
    /// Save the settings file after a view-only change (nothing for the machine).
    pub fn save_ui(&mut self) {
        if let Err(e) = self.cfg.save(&self.cfg_path) {
            self.toast(format!("Could not save config: {e}"));
        }
    }

    /// The cards of column `side` (0 = left), top to bottom.
    pub fn column_cards(&self, side: usize) -> Vec<String> {
        let u = &self.cfg.ui;
        let (l, r) = if u.left_cards.is_empty() && u.right_cards.is_empty() {
            (DEFAULT_LEFT.iter().map(|s| s.to_string()).collect(), DEFAULT_RIGHT.iter().map(|s| s.to_string()).collect())
        } else {
            (u.left_cards.clone(), u.right_cards.clone())
        };
        let v: Vec<String> = if side == 0 { l } else { r };
        v.into_iter().filter(|k| self.card_exists(k)).collect()
    }

    fn card_exists(&self, key: &str) -> bool {
        match button_id(key) {
            Some(id) => self.cfg.ui.button_cards.iter().any(|c| c.id == id),
            None => BUILTIN.iter().any(|(k, _)| *k == key),
        }
    }

    pub fn card_name(&self, key: &str) -> String {
        match button_id(key) {
            Some(id) => self.cfg.ui.button_cards.iter().find(|c| c.id == id).map_or("Buttons".into(), |c| c.title.clone()),
            None => BUILTIN.iter().find(|(k, _)| *k == key).map_or(key.to_string(), |(_, n)| super::i18n::t(n).to_string()),
        }
    }

    /// Put the columns into the settings (so they can be changed) and save.
    fn set_columns(&mut self, left: Vec<String>, right: Vec<String>) {
        self.cfg.ui.left_cards = left;
        self.cfg.ui.right_cards = right;
        self.save_ui();
    }

    /// Move card `key` into column `side` before position `at` (or to the end).
    pub fn move_card(&mut self, key: &str, side: usize, at: Option<usize>) {
        let mut cols = [self.column_cards(0), self.column_cards(1)];
        // Where it was, so a move down the same column lands where it was dropped.
        let from = cols.iter().enumerate().find_map(|(s, c)| c.iter().position(|k| k == key).map(|i| (s, i)));
        for c in &mut cols {
            c.retain(|k| k != key);
        }
        let mut at = at.unwrap_or(cols[side].len());
        if let Some((s, i)) = from {
            if s == side && i < at {
                at -= 1;
            }
        }
        let at = at.min(cols[side].len());
        cols[side].insert(at, key.to_string());
        let [l, r] = cols;
        self.set_columns(l, r);
    }

    pub fn remove_card(&mut self, key: &str) {
        let mut cols = [self.column_cards(0), self.column_cards(1)];
        for c in &mut cols {
            c.retain(|k| k != key);
        }
        let [l, r] = cols;
        self.set_columns(l, r);
    }

    /// Draw card `key`.
    fn draw_card(&mut self, ui: &mut egui::Ui, key: &str) {
        match key {
            "dro" => self.dro(ui),
            "jog" => self.jog_panel(ui),
            "torch" => self.torch_panel(ui),
            "map" => self.hmap_card(ui),
            "tools" => self.tools_panel(ui),
            "io" => self.io_panel(ui),
            "program" => self.run_panel(ui),
            "material" => self.params_panel(ui),
            "job" => self.job_tabs(ui),
            _ => {
                if let Some(id) = button_id(key) {
                    self.button_card(ui, id);
                }
            }
        }
    }

    /// A side column's cards (0 = left, 1 = right), with the docked camera
    /// picture among them, 6 px apart.
    pub(super) fn dock_column(&mut self, ui: &mut egui::Ui, side: usize) {
        let cards = self.column_cards(side);
        let name = ["left", "right"][side];
        let docked = self.cam_docked() == Some(name);
        let slot = self.cfg.ui.cam_slot.min(cards.len());
        let edit = self.cfg.ui.edit_layout;
        let mut mids = vec![];
        for (k, key) in cards.iter().enumerate() {
            if docked && slot == k {
                self.camera_card(ui);
                ui.add_space(6.0);
            }
            let top = ui.cursor().top();
            // Height map is beta: no card unless it is turned on.
            if key == "map" && !self.cfg.height_map.enabled && !edit {
                mids.push(top);
                continue;
            }
            if edit {
                self.card_bar(ui, side, k, key);
            }
            ui.push_id(key, |ui| self.draw_card(ui, key));
            mids.push((top + ui.cursor().top()) / 2.0);
            ui.add_space(6.0);
        }
        if docked && slot >= cards.len() {
            self.camera_card(ui);
            ui.add_space(6.0);
        }
        if edit {
            self.add_card_zone(ui, side);
        }
        self.dock_cols[side] = Some((ui.clip_rect(), mids));
    }

    /// Edit-layout bar above a card: drag it, or ▲ ▼ ⇄ ✕.
    fn card_bar(&mut self, ui: &mut egui::Ui, side: usize, k: usize, key: &str) {
        let h = 22.0;
        // Never wider than the column shows (a card too wide for it would
        // push ✕ ⇄ out of sight).
        let w = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left() - 2.0).max(60.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::drag());
        if resp.drag_started() {
            resp.dnd_set_drag_payload(Dragged(key.to_string()));
        }
        let hover_drop = resp.dnd_hover_payload::<Dragged>().is_some_and(|d| d.0 != key);
        let fill = if hover_drop { theme::ACCENT().gamma_multiply(0.35) } else { theme::CARD_HI() };
        ui.painter().rect_filled(rect, 5.0, fill);
        if hover_drop {
            ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(2.0, theme::ACCENT()));
        }
        ui.painter().text(rect.left_center() + Vec2::new(8.0, 0.0), Align2::LEFT_CENTER, format!("⠿  {}", self.card_name(key)), FontId::proportional(12.0), theme::TEXT());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        if let Some(d) = resp.dnd_release_payload::<Dragged>() {
            if d.0 != key {
                self.move_card(&d.0, side, Some(k));
            }
        }
        // Buttons on the right of the bar.
        let n = self.column_cards(side).len();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(4.0, 1.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
        if child.small_button("✕").on_hover_text("Take this card off (+ Add card brings it back)").clicked() {
            self.remove_card(key);
        }
        if child.small_button("⇄").on_hover_text("To the other side").clicked() {
            self.move_card(key, 1 - side, None);
        }
        if child.add_enabled(k + 1 < n, egui::Button::new("▼").small()).clicked() {
            self.move_card(key, side, Some(k + 2));
        }
        if child.add_enabled(k > 0, egui::Button::new("▲").small()).clicked() {
            self.move_card(key, side, Some(k - 1));
        }
        ui.add_space(2.0);
    }

    /// End of a column in edit mode: drop a card here, or add one.
    fn add_card_zone(&mut self, ui: &mut egui::Ui, side: usize) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), egui::Sense::hover());
        let hover = resp.dnd_hover_payload::<Dragged>().is_some();
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, if hover { theme::ACCENT() } else { theme::BORDER() }), egui::StrokeKind::Inside);
        if let Some(d) = resp.dnd_release_payload::<Dragged>() {
            self.move_card(&d.0, side, None);
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let shown: Vec<String> = [self.column_cards(0), self.column_cards(1)].concat();
        child.menu_button("+ Add card", |ui| {
            let mut any = false;
            for (k, name) in BUILTIN {
                if !shown.iter().any(|s| s == k) {
                    any = true;
                    if ui.button(name).clicked() {
                        self.move_card(k, side, None);
                        ui.close();
                    }
                }
            }
            let hidden: Vec<(u32, String)> =
                self.cfg.ui.button_cards.iter().filter(|c| !shown.contains(&button_key(c.id))).map(|c| (c.id, c.title.clone())).collect();
            for (id, title) in hidden {
                any = true;
                if ui.button(format!("{title} (buttons)")).clicked() {
                    self.move_card(&button_key(id), side, None);
                    ui.close();
                }
            }
            if any {
                ui.separator();
            }
            if ui.button("New button card").clicked() {
                let id = self.cfg.ui.button_cards.iter().map(|c| c.id).max().map_or(1, |m| m + 1);
                self.cfg.ui.button_cards.push(ButtonCard { id, ..Default::default() });
                self.move_card(&button_key(id), side, None);
                self.card_edit = Some(id);
                ui.close();
            }
        });
        child.label(RichText::new("or drop a card here").small().color(theme::MUTED()));
    }

    /// Name a button shows when it has no label of its own.
    fn action_name(&self, a: ButtonAction) -> String {
        match a {
            ButtonAction::Nothing => "(nothing)".into(),
            ButtonAction::Output(n) => format!("OUT{n}"),
            ButtonAction::ExpOutput(n) => {
                let name = self.cfg.expander.outputs.get(n as usize - 1).map(|o| o.name.trim()).filter(|s| !s.is_empty());
                name.map_or(format!("Exp out {n}"), str::to_string)
            }
            ButtonAction::Flag(n) => self.cfg.vars.get(n).map_or(format!("Flag {}", n + 1), |v| v.name.clone()),
            ButtonAction::Macro(n) => self.cfg.macros.get(n).map_or(format!("Macro {}", n + 1), |m| m.name.clone()),
            ButtonAction::FKey(n) => self.fkey_label(n).map_or(format!("F{}", n + 1), |(l, _)| l),
        }
    }

    /// On / off now, for buttons that switch something.
    fn action_state(&self, a: ButtonAction) -> Option<bool> {
        match a {
            ButtonAction::Output(n) => Some(match self.st.diag {
                Some(g) => g.output(n),
                None => if n == 1 { self.st.out1 } else { self.st.out2 },
            }),
            ButtonAction::ExpOutput(n) => Some((1..=32).contains(&n) && self.st.exp.outputs & (1 << (n - 1)) != 0),
            ButtonAction::Flag(n) => Some(self.st.vars.get(n).copied().unwrap_or(false)),
            // Lit for a moment when run (from here, a key or the gamepad).
            ButtonAction::Macro(n) => Some(self.flashing(&format!("macro{n}"))),
            ButtonAction::FKey(n) => Some(self.flashing(&format!("fkey{n}"))),
            _ => None,
        }
    }

    fn run_action(&mut self, a: ButtonAction) {
        let on = self.action_state(a).unwrap_or(false);
        match a {
            ButtonAction::Nothing => {}
            ButtonAction::Output(n) => self.machine.send(Cmd::Output { n, on: !on }),
            ButtonAction::ExpOutput(n) => self.machine.send(Cmd::ExpOutput { n, on: !on }),
            ButtonAction::Flag(n) => self.machine.send(Cmd::SetVar { n, on: !on }),
            ButtonAction::Macro(n) => self.run_macro(n),
            ButtonAction::FKey(n) => self.run_fkey(n),
        }
    }

    /// One of your button cards.
    fn button_card(&mut self, ui: &mut egui::Ui, id: u32) {
        let Some(card) = self.cfg.ui.button_cards.iter().find(|c| c.id == id).cloned() else { return };
        let busy = self.busy();
        let edit = self.cfg.ui.edit_layout;
        let (_, bg) = theme::card_bg(ui, &button_key(id), &card.title, |ui| {
            if card.buttons.is_empty() {
                ui.label(RichText::new(if edit { "No buttons yet: right-click → Edit buttons" } else { "No buttons yet" }).small().color(theme::MUTED()));
                return;
            }
            let per = card.per_row.clamp(1, 6) as usize;
            let gap = 6.0;
            // Buttons share the column's width exactly (long labels wrap or
            // are cut short), so the card never gets wider than the column.
            let avail = ui.available_width().min(ui.clip_rect().width() - 8.0).max(40.0);
            ui.set_max_width(avail);
            let w = ((avail - gap * (per as f32 - 1.0)) / per as f32).max(16.0);
            let h = card.height.clamp(20.0, 120.0);
            let font = (h * 0.36).clamp(11.0, 22.0);
            ui.spacing_mut().item_spacing = Vec2::splat(gap);
            // Each button in its own fixed cell, so rows always line up.
            for row in card.buttons.chunks(per) {
                let (row_rect, _) = ui.allocate_exact_size(Vec2::new(avail, h), egui::Sense::hover());
                {
                    for (k, b) in row.iter().enumerate() {
                        let cell = egui::Rect::from_min_size(row_rect.min + Vec2::new(k as f32 * (w + gap), 0.0), Vec2::new(w, h));
                        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(cell).layout(egui::Layout::top_down(egui::Align::Min)));
                        let ui = &mut cui;
                        let label = if b.label.trim().is_empty() { self.action_name(b.action) } else { b.label.clone() };
                        let state = self.action_state(b.action);
                        let enabled = match b.action {
                            ButtonAction::Nothing => false,
                            ButtonAction::Output(_) | ButtonAction::Macro(_) | ButtonAction::FKey(_) => !busy,
                            _ => true,
                        };
                        let on = state == Some(true);
                        let text = RichText::new(label).size(font).color(if on { theme::BG() } else { theme::TEXT() });
                        let full = label_text_for_tip(&b.label, &self.action_name(b.action));
                        let mut btn = egui::Button::new(text).wrap();
                        if on {
                            btn = btn.fill(theme::OK());
                        }
                        let r = ui.add_enabled_ui(enabled, |ui| ui.add_sized(Vec2::new(w, h), btn)).inner.on_hover_text(full);
                        let r = match state {
                            Some(s) => r.on_hover_text(if s { "On – click to switch off" } else { "Off – click to switch on" }),
                            None => r,
                        };
                        if r.clicked() {
                            self.run_action(b.action);
                        }
                    }
                }
            }
        });
        bg.context_menu(|ui| {
            if edit {
                if ui.button("Edit buttons…").clicked() {
                    self.card_edit = Some(id);
                    ui.close();
                }
                if ui.button("Take this card off").on_hover_text("+ Add card brings it back").clicked() {
                    self.remove_card(&button_key(id));
                    ui.close();
                }
            } else {
                ui.label(RichText::new("Locked: Settings → Software → Edit layout").small().color(theme::MUTED()));
            }
        });
    }

    /// Choices for a button's action, with their names.
    fn action_choices(&self) -> Vec<ButtonAction> {
        let mut v = vec![ButtonAction::Nothing, ButtonAction::Output(1), ButtonAction::Output(2)];
        if self.cfg.expander.enabled {
            let n = self.cfg.expander.outputs.len().clamp(1, 32);
            v.extend((1..=n as u8).map(ButtonAction::ExpOutput));
        }
        v.extend((0..self.cfg.vars.len()).map(ButtonAction::Flag));
        v.extend((0..self.cfg.macros.len()).map(ButtonAction::Macro));
        v.extend((0..12).filter(|&n| self.fkey_label(n).is_some()).map(ButtonAction::FKey));
        v
    }

    fn action_text(&self, a: ButtonAction) -> String {
        match a {
            ButtonAction::Nothing => "Nothing".into(),
            ButtonAction::Output(n) => format!("Switch OUT{n}"),
            ButtonAction::ExpOutput(n) => format!("Switch expander output {n} ({})", self.action_name(a)),
            ButtonAction::Flag(_) => format!("Switch flag: {}", self.action_name(a)),
            ButtonAction::Macro(_) => format!("Run macro: {}", self.action_name(a)),
            ButtonAction::FKey(n) => format!("F{}: {}", n + 1, self.action_name(a)),
        }
    }

    /// The button card editor window.
    pub(super) fn card_edit_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.card_edit else { return };
        if !self.cfg.ui.edit_layout {
            self.card_edit = None;
            return;
        }
        let Some(ci) = self.cfg.ui.button_cards.iter().position(|c| c.id == id) else {
            self.card_edit = None;
            return;
        };
        let choices = self.action_choices();
        let texts: Vec<String> = choices.iter().map(|&a| self.action_text(a)).collect();
        let mut card = self.cfg.ui.button_cards[ci].clone();
        let mut open = true;
        let mut delete = false;
        egui::Window::new("Button card").open(&mut open).collapsible(false).resizable(false).default_width(460.0).show(ctx, |ui| {
            egui::Grid::new("bc_head").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Title");
                ui.add(egui::TextEdit::singleline(&mut card.title).desired_width(220.0));
                ui.end_row();
                ui.label("Buttons per row");
                ui.add(egui::Slider::new(&mut card.per_row, 1..=6));
                ui.end_row();
                ui.label("Button height");
                ui.add(egui::Slider::new(&mut card.height, 20.0..=120.0).suffix(" pt").max_decimals(0));
                ui.end_row();
            });
            ui.separator();
            let mut remove = None;
            let mut swap = None;
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                egui::Grid::new("bc_buttons").num_columns(4).spacing([8.0, 6.0]).show(ui, |ui| {
                    let n = card.buttons.len();
                    for (i, b) in card.buttons.iter_mut().enumerate() {
                        ui.add(egui::TextEdit::singleline(&mut b.label).hint_text(self.action_name(b.action)).desired_width(120.0));
                        let sel = choices.iter().position(|&a| a == b.action).map_or_else(|| self.action_text(b.action), |k| texts[k].clone());
                        egui::ComboBox::from_id_salt(("bc_act", i)).width(220.0).selected_text(sel).show_ui(ui, |ui| {
                            for (k, &a) in choices.iter().enumerate() {
                                ui.selectable_value(&mut b.action, a, texts[k].as_str());
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.add_enabled(i > 0, egui::Button::new("▲").small()).clicked() {
                                swap = Some((i, i - 1));
                            }
                            if ui.add_enabled(i + 1 < n, egui::Button::new("▼").small()).clicked() {
                                swap = Some((i, i + 1));
                            }
                        });
                        if ui.small_button("✕").clicked() {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                });
            });
            if let Some((a, b)) = swap {
                card.buttons.swap(a, b);
            }
            if let Some(i) = remove {
                card.buttons.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add button").clicked() {
                    card.buttons.push(CardButton::default());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new("Delete card").color(theme::DANGER())).clicked() {
                        delete = true;
                    }
                });
            });
            ui.label(RichText::new("Empty name = named after what it does. Changes save as you go.").small().color(theme::MUTED()));
        });
        if delete {
            self.cfg.ui.button_cards.remove(ci);
            self.remove_card(&button_key(id));
            self.card_edit = None;
            return;
        }
        if card != self.cfg.ui.button_cards[ci] {
            self.cfg.ui.button_cards[ci] = card;
            self.save_ui();
        }
        if !open {
            self.card_edit = None;
        }
    }
}

/// A button's full label for its tooltip (its own text, else the action's name).
fn label_text_for_tip(label: &str, action: &str) -> String {
    if label.trim().is_empty() { action.to_string() } else { label.to_string() }
}