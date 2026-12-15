//! Colour themes and shared widgets. The colours are read through functions
//! (`theme::ACCENT()` …) so the palette can be switched at runtime
//! (Settings → Software → Theme).
#![allow(non_snake_case)]

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, Stroke, TextStyle};
use std::sync::RwLock;

#[derive(Clone, Copy)]
pub struct Palette {
    pub name: &'static str,
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub card_hi: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub torch: Color32,
    pub cut: Color32,
    pub done: Color32,
    pub grid_minor: Color32,
    pub grid_major: Color32,
    pub bed: Color32,
    /// Status and axis colours (darker on the light theme so they read).
    pub axis_x: Color32,
    pub axis_y: Color32,
    pub axis_z: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    /// Canvas: lead-ins, scribe paths, the path being cut, material outline.
    pub lead: Color32,
    pub mark: Color32,
    pub current: Color32,
    pub material: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The themes offered in Settings. The first is the default.
pub const THEMES: [Palette; 5] = [
    Palette {
        name: "High contrast",
        dark: true,
        bg: rgb(0x000000),
        panel: rgb(0x0a0a0a),
        card: rgb(0x141414),
        card_hi: rgb(0x262626),
        hover: rgb(0x333333),
        border: rgb(0x5a5a5a),
        text: rgb(0xffffff),
        muted: rgb(0xbdbdbd),
        accent: rgb(0xffb000),
        torch: rgb(0xff3d00),
        cut: rgb(0x00e5ff),
        done: rgb(0xffb000),
        grid_minor: rgb(0x101010),
        grid_major: rgb(0x262626),
        bed: Color32::from_rgba_premultiplied(0x10, 0x10, 0x10, 40),
        axis_x: rgb(0xff5f5f),
        axis_y: rgb(0x4ade80),
        axis_z: rgb(0x60a5fa),
        ok: rgb(0x22c55e),
        warn: rgb(0xf59e0b),
        danger: rgb(0xe53e3e),
        lead: rgb(0xfacc15),
        mark: rgb(0xc084fc),
        current: rgb(0xffffff),
        material: rgb(0x38bdf8),
    },
    Palette {
        name: "Orange & grey",
        dark: true,
        bg: rgb(0x111213),
        panel: rgb(0x1b1c1e),
        card: rgb(0x26272a),
        card_hi: rgb(0x38393d),
        hover: rgb(0x47494e),
        border: rgb(0x5f6066),
        text: rgb(0xf6f4f0),
        muted: rgb(0xbcb7ae),
        accent: rgb(0xff9a2e),
        torch: rgb(0xffd23f),
        cut: rgb(0xe8ebef),
        done: rgb(0xff9a2e),
        grid_minor: rgb(0x1c1d1f),
        grid_major: rgb(0x303236),
        bed: Color32::from_rgba_premultiplied(0x18, 0x14, 0x10, 40),
        axis_x: rgb(0xff5f5f),
        axis_y: rgb(0x4ade80),
        axis_z: rgb(0x60a5fa),
        ok: rgb(0x22c55e),
        warn: rgb(0xf59e0b),
        danger: rgb(0xe53e3e),
        lead: rgb(0xfacc15),
        mark: rgb(0xc084fc),
        current: rgb(0xffffff),
        material: rgb(0x38bdf8),
    },

    Palette {
        name: "Workshop light",
        dark: false,
        // Paper, not white: nothing brighter than a sheet of kraft card.
        bg: rgb(0xd9d5cc),
        panel: rgb(0xc4bfb4),
        card: rgb(0xe4e0d7),
        card_hi: rgb(0xd2cdc2),
        hover: rgb(0xc6c0b4),
        border: rgb(0x958f84),
        text: rgb(0x1e1c19),
        muted: rgb(0x4f4b44),
        accent: rgb(0xb34700),
        torch: rgb(0xd33a00),
        cut: rgb(0x0b2f6b),
        done: rgb(0xb34700),
        grid_minor: rgb(0xcdc8be),
        grid_major: rgb(0xb5afa3),
        bed: Color32::from_rgba_premultiplied(0x30, 0x30, 0x30, 20),
        axis_x: rgb(0xc01818),
        axis_y: rgb(0x157030),
        axis_z: rgb(0x1745c0),
        ok: rgb(0x13702f),
        warn: rgb(0xa84800),
        danger: rgb(0xc01818),
        lead: rgb(0x0f766e),
        mark: rgb(0x7e22ce),
        current: rgb(0x000000),
        material: rgb(0x0369a1),
    },

    Palette {
        name: "Soft grey",
        dark: true,
        // Between the dark and light themes: mid grey, soft text.
        bg: rgb(0x3b3e43),
        panel: rgb(0x33363a),
        card: rgb(0x46494f),
        card_hi: rgb(0x55595f),
        hover: rgb(0x62666d),
        border: rgb(0x767a81),
        text: rgb(0xe8e5df),
        muted: rgb(0xb8b4ac),
        accent: rgb(0xf0a04b),
        torch: rgb(0xffc94a),
        cut: rgb(0xd7e3ef),
        done: rgb(0xf0a04b),
        grid_minor: rgb(0x41444a),
        grid_major: rgb(0x52565c),
        bed: Color32::from_rgba_premultiplied(0x30, 0x32, 0x36, 40),
        axis_x: rgb(0xff7b7b),
        axis_y: rgb(0x6ee39a),
        axis_z: rgb(0x7fb6ff),
        ok: rgb(0x4ade80),
        warn: rgb(0xfbbf24),
        danger: rgb(0xf87171),
        lead: rgb(0xfde047),
        mark: rgb(0xd8b4fe),
        current: rgb(0xffffff),
        material: rgb(0x7dd3fc),
    },

    Palette {
        name: "Steel blue",
        dark: true,
        bg: rgb(0x0d1117),
        panel: rgb(0x131820),
        card: rgb(0x1a212c),
        card_hi: rgb(0x2a3546),
        hover: rgb(0x36445a),
        border: rgb(0x46546b),
        text: rgb(0xeef2f7),
        muted: rgb(0xa8b4c6),
        accent: rgb(0x22d3ee),
        torch: rgb(0xff8c1a),
        cut: rgb(0x38bdf8),
        done: rgb(0xff9f43),
        grid_minor: rgb(0x161d27),
        grid_major: rgb(0x26313f),
        bed: Color32::from_rgba_premultiplied(0x07, 0x09, 0x0c, 40),
        axis_x: rgb(0xff5f5f),
        axis_y: rgb(0x4ade80),
        axis_z: rgb(0x60a5fa),
        ok: rgb(0x22c55e),
        warn: rgb(0xf59e0b),
        danger: rgb(0xe53e3e),
        lead: rgb(0xfacc15),
        mark: rgb(0xc084fc),
        current: rgb(0xffffff),
        material: rgb(0x38bdf8),
    },
];

static CURRENT: RwLock<Palette> = RwLock::new(THEMES[0]);

fn p() -> Palette {
    *CURRENT.read().unwrap()
}

pub fn BG() -> Color32 { p().bg }
pub fn PANEL() -> Color32 { p().panel }
pub fn CARD() -> Color32 { p().card }
pub fn CARD_HI() -> Color32 { p().card_hi }
pub fn HOVER() -> Color32 { p().hover }
pub fn BORDER() -> Color32 { p().border }
pub fn TEXT() -> Color32 { p().text }
pub fn MUTED() -> Color32 { p().muted }
pub fn ACCENT() -> Color32 { p().accent }
pub fn TORCH() -> Color32 { p().torch }
pub fn CUT() -> Color32 { p().cut }
pub fn DONE() -> Color32 { p().done }
pub fn GRID_MINOR() -> Color32 { p().grid_minor }
pub fn GRID_MAJOR() -> Color32 { p().grid_major }
pub fn BED() -> Color32 { p().bed }
// Status and axis colours mean the same in every theme; the light theme
// has darker shades so they read on white.
pub fn AXIS_X() -> Color32 { p().axis_x }
pub fn AXIS_Y() -> Color32 { p().axis_y }
pub fn AXIS_Z() -> Color32 { p().axis_z }
pub fn OK() -> Color32 { p().ok }
pub fn WARN() -> Color32 { p().warn }
pub fn DANGER() -> Color32 { p().danger }
pub fn LEAD() -> Color32 { p().lead }
pub fn MARK() -> Color32 { p().mark }
/// Marker pen paths: the scribe colour shifted so the two are told apart.
pub fn PEN() -> Color32 {
    let m = p().mark;
    Color32::from_rgb(m.b(), m.r(), m.g())
}
pub fn CURRENT_PATH() -> Color32 { p().current }
pub fn MATERIAL() -> Color32 { p().material }

/// Switch to the theme named `name` (unknown names: the default) and restyle.
pub fn apply(ctx: &egui::Context, name: &str) {
    let pal = THEMES.iter().find(|t| t.name == name).copied().unwrap_or(THEMES[0]);
    *CURRENT.write().unwrap() = pal;

    let mut v = if pal.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = pal.panel;
    v.window_fill = pal.card;
    v.extreme_bg_color = pal.bg;
    v.faint_bg_color = pal.card_hi;
    v.override_text_color = Some(pal.text);
    v.window_stroke = Stroke::new(1.0, pal.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = pal.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, pal.accent);
    let r = CornerRadius::same(6);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_fill = pal.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    v.widgets.inactive.bg_fill = pal.card_hi;
    v.widgets.inactive.weak_bg_fill = pal.card_hi;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    v.widgets.hovered.weak_bg_fill = pal.hover;
    v.widgets.hovered.bg_fill = pal.hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.accent.gamma_multiply(0.6));
    v.widgets.active.weak_bg_fill = pal.accent.gamma_multiply(0.4);
    v.widgets.active.bg_fill = pal.accent.gamma_multiply(0.4);
    ctx.set_visuals(v);

    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 26.0;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(17.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(14.0));
    });
}

/// A rounded card with a small uppercase title.
pub fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD())
        .stroke(Stroke::new(1.0, BORDER()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(egui::RichText::new(title.to_uppercase()).size(11.5).strong().color(MUTED()));
                ui.add_space(4.0);
            }
            add(ui)
        })
        .inner
}

/// A card that can be right-clicked: the returned response covers the card's
/// background (where no button is), for `context_menu`. Buttons inside keep
/// their own clicks: the background is registered before them, using the
/// card's size from the frame before.
pub fn card_bg<R>(ui: &mut egui::Ui, id: &str, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, egui::Response) {
    let id = ui.scope_id().with(("card_bg", id));
    let prev: Option<egui::Rect> = ui.ctx().data(|d| d.get_temp(id));
    let bg = ui.interact(prev.unwrap_or(egui::Rect::NOTHING), id, egui::Sense::click());
    let r = card_box(ui, Margin::same(12), |ui| {
            if !title.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(super::i18n::t(title).to_uppercase()).size(11.5).strong().color(MUTED()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new("⋯").size(12.0).color(MUTED())).on_hover_text("Right-click the card: what it shows and how");
                    });
                });
                ui.add_space(4.0);
            }
            add(ui)
        });
    let rect = r.1;
    ui.ctx().data_mut(|d| d.insert_temp(id, rect));
    if prev != Some(rect) {
        ui.ctx().request_repaint();
    }
    (r.0, bg)
}

/// A card frame exactly as wide as the column: its content can't make it
/// wider (a too-wide row is cut off inside the card instead of pushing the
/// card past the side bar).
/// Returns the content's result and the card's rect.
pub fn card_box<R>(ui: &mut egui::Ui, m: Margin, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, egui::Rect) {
    let w = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left()).max(40.0);
    let top = ui.cursor().min;
    let bg = ui.painter().add(egui::Shape::Noop);
    let ms = m.sum();
    let inner = egui::Rect::from_min_size(top + egui::vec2(m.left as f32, m.top as f32), egui::vec2((w - ms.x).max(10.0), f32::INFINITY));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_width(inner.width());
    child.shrink_clip_rect(egui::Rect::from_min_max(top, egui::pos2(top.x + w - 2.0, f32::INFINITY)));
    let r = add(&mut child);
    let rect = egui::Rect::from_min_size(top, egui::vec2(w, child.min_rect().height() + ms.y));
    ui.painter().set(bg, egui::epaint::RectShape::new(rect, CornerRadius::same(10), CARD(), Stroke::new(1.0, BORDER()), egui::StrokeKind::Inside));
    ui.allocate_rect(rect, egui::Sense::hover());
    (r, rect)
}

/// A card whose body folds away under its title (remembered by egui).
pub fn card_fold(ui: &mut egui::Ui, title: &str, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    card_box(ui, Margin::symmetric(12, 8), |ui| {
            egui::CollapsingHeader::new(egui::RichText::new(super::i18n::t(title).to_uppercase()).size(11.5).strong().color(MUTED()))
                .id_salt(title)
                .default_open(open)
                .show_unindented(ui, add);
        });
}

/// Small coloured status lamp + label.
pub fn lamp(ui: &mut egui::Ui, on: bool, color: Color32, label: &str) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    let c = if on { color } else { color.gamma_multiply(0.18) };
    ui.painter().circle_filled(r.center(), 5.0, c);
    if on {
        ui.painter().circle_filled(r.center(), 8.0, color.gamma_multiply(0.15));
    }
    ui.label(egui::RichText::new(label).size(12.5).color(if on { TEXT() } else { MUTED() }));
}

/// Big filled action button.
/// Show a button as pressed (by a key, the gamepad or an input).
pub fn lit(ui: &egui::Ui, rect: egui::Rect) {
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(6), Color32::from_white_alpha(40));
    p.rect_stroke(rect, egui::CornerRadius::same(6), egui::Stroke::new(3.0, ACCENT()), egui::StrokeKind::Inside);
}

pub fn big_button(ui: &mut egui::Ui, text: &str, color: Color32, enabled: bool, size: egui::Vec2) -> egui::Response {
    let fill = if enabled { color } else { color.gamma_multiply(0.25) };
    ui.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(super::i18n::t(text)).size(16.0).strong().color(Color32::WHITE))
            .fill(fill)
            .corner_radius(CornerRadius::same(8))
            .min_size(size),
    )
}

/// Fonts: the bold title font (Windows' Segoe UI Bold when there is one,
/// else the normal font) and, for Chinese, Microsoft YaHei after the
/// normal fonts.
pub fn load_fonts(ctx: &egui::Context, cjk: bool) {
    let mut fonts = egui::FontDefinitions::default();
    if cjk {
        if let Some(b) = [r"C:\Windows\Fonts\msyh.ttc", r"C:\Windows\Fonts\simsun.ttc"].iter().find_map(|p| std::fs::read(p).ok()) {
            fonts.font_data.insert("cjk".into(), std::sync::Arc::new(egui::FontData::from_owned(b)));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push("cjk".into());
            }
        }
    }
    let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeuib.ttf") else {
        fonts.families.insert(egui::FontFamily::Name("bold".into()), fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
        ctx.set_fonts(fonts);
        return;
    };
    fonts.font_data.insert("bold".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
    let mut fam = vec!["bold".to_string()];
    fam.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(egui::FontFamily::Name("bold".into()), fam);
    ctx.set_fonts(fonts);
}

/// The bold title font at `size` (the normal font if it didn't load).
pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("bold".into()))
}