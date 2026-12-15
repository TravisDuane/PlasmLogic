//! Top-down webcam on the gantry: a live picture with a crosshair over the
//! point straight below the camera. The camera is a head point like the
//! laser (Settings → Camera: its offset from the torch), so the position
//! readout, part snapping and "Move camera here" work with it.
//!
//! The picture is a window, or a card docked in the left / right column
//! (drag the window onto a column; drag the card's title out to float it).
//! Right-click the picture for exposure, focus and the other controls.
//!
//! Frames are read on their own thread (Windows Media Foundation) and
//! decoded there; the GUI only uploads the newest one.

use super::camctl::{self, CtlInfo};
use super::{theme, App};
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use mp_core::config::CameraConfig;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Picture settings the reader thread applies (flip, turn).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Look {
    flip_h: bool,
    flip_v: bool,
    rotate: u16,
}

enum Msg {
    Started(String),
    Frame(egui::ColorImage),
    Failed(String),
    /// The camera's picture controls (or why they can't be read).
    Controls(Result<Vec<CtlInfo>, String>),
}

/// Control changes for the reader thread: (key, automatic, value).
type CtlSet = Vec<(String, bool, i32)>;

#[derive(Default)]
pub struct Cam {
    /// The camera picture is shown (window or card).
    pub open: bool,
    rx: Option<Receiver<Msg>>,
    ctl_tx: Option<Sender<CtlSet>>,
    stop: Option<Arc<AtomicBool>>,
    look: Arc<Mutex<Look>>,
    /// Device the thread was started for.
    device: Option<u32>,
    tex: Option<egui::TextureHandle>,
    pub status: String,
    /// The full error behind a short status line.
    pub detail: String,
    /// Camera lost or not found: try opening it again at this time.
    retry_at: Option<Instant>,
    last_frame: Option<Instant>,
    /// Cameras found by "Look for cameras".
    pub found: Vec<String>,
    /// Picture controls the camera has (read when it starts).
    pub controls: Vec<CtlInfo>,
    pub ctl_note: String,
    /// Controls changed from the right-click menu, not saved yet.
    dirty: bool,
    /// Window: where it was last frame, and whether it is being dragged.
    win_pos: Option<egui::Pos2>,
    win_drag: bool,
    /// Float the window here (just undocked).
    float_at: Option<egui::Pos2>,
    /// Picture zoom about the crosshair (right-click): 1, 2, 5, 10 (0 = 1).
    pub zoom: f32,
}

impl Drop for Cam {
    fn drop(&mut self) {
        self.stop_thread();
    }
}

impl Cam {
    fn stop_thread(&mut self) {
        if let Some(s) = self.stop.take() {
            s.store(true, Ordering::Relaxed);
        }
        self.rx = None;
        self.ctl_tx = None;
        self.device = None;
    }

    fn start(&mut self, cfg: &CameraConfig) {
        self.stop_thread();
        let (tx, rx) = sync_channel::<Msg>(4);
        let (ctl_tx, ctl_rx) = channel::<CtlSet>();
        let stop = Arc::new(AtomicBool::new(false));
        let dev = cfg.device;
        let look = self.look.clone();
        let stop2 = stop.clone();
        let initial: CtlSet = cfg.controls.iter().map(|c| (c.key.clone(), c.auto, c.value)).collect();
        std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || reader(dev, look, stop2, tx, ctl_rx, initial))
            .ok();
        self.rx = Some(rx);
        self.ctl_tx = Some(ctl_tx);
        self.stop = Some(stop);
        self.device = Some(dev);
        self.status = format!("Camera {}", dev + 1);
        self.tex = None;
        self.controls.clear();
        self.ctl_note = "Loading controls".into();
    }

    /// Names of the cameras Windows has (index order).
    pub fn list(&mut self) {
        self.found = match nokhwa::query(nokhwa::utils::ApiBackend::MediaFoundation) {
            Ok(v) => v.iter().map(|c| c.human_name()).collect(),
            Err(e) => {
                self.status = format!("Could not list cameras: {e}");
                vec![]
            }
        };
    }

    /// Send a control change to the camera (applied by the reader thread).
    fn set_control(&mut self, key: &str, auto: bool, value: i32) {
        if let Some(c) = self.controls.iter_mut().find(|c| c.key == key) {
            c.auto = auto;
            c.value = value;
        }
        if let Some(tx) = &self.ctl_tx {
            let _ = tx.send(vec![(key.to_string(), auto, value)]);
        }
    }

    /// The picture is running.
    pub fn running(&self) -> bool {
        self.rx.is_some()
    }
}

/// Reader thread: put the saved picture controls on the camera, open it,
/// decode frames and send the newest (about 15 a second) until told to stop.
fn reader(dev: u32, look: Arc<Mutex<Look>>, stop: Arc<AtomicBool>, tx: std::sync::mpsc::SyncSender<Msg>, ctl_rx: Receiver<CtlSet>, initial: CtlSet) {
    use nokhwa::utils::{CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType};
    static FORMATS: [FrameFormat; 6] =
        [FrameFormat::MJPEG, FrameFormat::YUYV, FrameFormat::NV12, FrameFormat::RAWRGB, FrameFormat::RAWBGR, FrameFormat::GRAY];
    // Saved controls first, while nothing else has the camera open.
    if !initial.is_empty() {
        if let Err(e) = camctl::apply(dev, &initial) {
            let _ = tx.send(Msg::Failed(format!("Saved picture controls not set: {e}")));
        }
    }
    let _ = tx.send(Msg::Controls(camctl::read_all(dev)));
    let open = || -> Result<nokhwa::Camera, String> {
        let req = RequestedFormat::with_formats(RequestedFormatType::AbsoluteHighestFrameRate, &FORMATS);
        let mut cam = nokhwa::Camera::new(CameraIndex::Index(dev), req).map_err(|e| format!("Camera {} not opened: {e}", dev + 1))?;
        cam.open_stream().map_err(|e| format!("Camera {} would not start: {e}", dev + 1))?;
        Ok(cam)
    };
    let mut cam = match open() {
        Ok(c) => Some(c),
        Err(e) => {
            let _ = tx.send(Msg::Failed(e));
            return;
        }
    };
    if let Some(c) = &cam {
        let res = c.resolution();
        let _ = tx.send(Msg::Started(format!("{} · {}×{} {}", c.info().human_name(), res.width(), res.height(), c.frame_format())));
    }
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut fails = 0;
    while !stop.load(Ordering::Relaxed) {
        // Control changes: the newest of each.
        let mut sets: CtlSet = vec![];
        while let Ok(v) = ctl_rx.try_recv() {
            for s in v {
                sets.retain(|x| x.0 != s.0);
                sets.push(s);
            }
        }
        if !sets.is_empty() {
            let r = match camctl::apply(dev, &sets) {
                Ok(()) => Ok(()),
                Err(_) => {
                    // The driver may not let the camera be opened twice: let
                    // go of the picture for a moment.
                    if let Some(mut c) = cam.take() {
                        let _ = c.stop_stream();
                    }
                    let r = camctl::apply(dev, &sets);
                    let _ = tx.send(Msg::Controls(camctl::read_all(dev)));
                    match open() {
                        Ok(c) => cam = Some(c),
                        Err(e) => {
                            let _ = tx.send(Msg::Failed(e));
                            return;
                        }
                    }
                    r
                }
            };
            if let Err(e) = r {
                let _ = tx.send(Msg::Controls(Err(format!("Not set: {e}"))));
            }
        }
        let Some(c) = cam.as_mut() else { break };
        let frame = match c.frame() {
            Ok(f) => f,
            Err(e) => {
                fails += 1;
                if fails > 30 {
                    let _ = tx.send(Msg::Failed(format!("Camera stopped sending pictures: {e}")));
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        fails = 0;
        // About 15 pictures a second is plenty for lining up.
        if last.elapsed() < Duration::from_millis(66) {
            continue;
        }
        last = Instant::now();
        let r = frame.resolution();
        let Some(rgb) = decode(frame.buffer(), r.width() as usize, r.height() as usize, frame.source_frame_format()) else { continue };
        let l = *look.lock().unwrap();
        let img = orient(rgb, l);
        match tx.try_send(Msg::Frame(img)) {
            Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => {}
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
        }
    }
    if let Some(mut c) = cam {
        let _ = c.stop_stream();
    }
}

/// A frame as RGB8 (w, h, bytes).
type Rgb = (usize, usize, Vec<u8>);

fn decode(buf: &[u8], w: usize, h: usize, fmt: nokhwa::utils::FrameFormat) -> Option<Rgb> {
    use nokhwa::utils::FrameFormat as F;
    let clamp = |v: f32| v.clamp(0.0, 255.0) as u8;
    let yuv = |y: u8, u: u8, v: u8| {
        let (y, u, v) = (y as f32 - 16.0, u as f32 - 128.0, v as f32 - 128.0);
        [clamp(1.164 * y + 1.596 * v), clamp(1.164 * y - 0.392 * u - 0.813 * v), clamp(1.164 * y + 2.017 * u)]
    };
    match fmt {
        F::MJPEG => {
            let img = image::load_from_memory_with_format(buf, image::ImageFormat::Jpeg).ok()?.to_rgb8();
            Some((img.width() as usize, img.height() as usize, img.into_raw()))
        }
        F::YUYV => {
            if buf.len() < w * h * 2 {
                return None;
            }
            let mut out = Vec::with_capacity(w * h * 3);
            for c in buf[..w * h * 2].chunks_exact(4) {
                out.extend_from_slice(&yuv(c[0], c[1], c[3]));
                out.extend_from_slice(&yuv(c[2], c[1], c[3]));
            }
            Some((w, h, out))
        }
        F::NV12 => {
            if buf.len() < w * h * 3 / 2 {
                return None;
            }
            let (ys, uv) = buf.split_at(w * h);
            let mut out = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                for x in 0..w {
                    let k = (y / 2) * w + (x / 2) * 2;
                    out.extend_from_slice(&yuv(ys[y * w + x], uv[k], uv[k + 1]));
                }
            }
            Some((w, h, out))
        }
        F::RAWRGB => (buf.len() >= w * h * 3).then(|| (w, h, buf[..w * h * 3].to_vec())),
        F::RAWBGR => (buf.len() >= w * h * 3).then(|| (w, h, buf[..w * h * 3].chunks_exact(3).flat_map(|p| [p[2], p[1], p[0]]).collect())),
        F::GRAY => (buf.len() >= w * h).then(|| (w, h, buf[..w * h].iter().flat_map(|&g| [g, g, g]).collect())),
    }
}

/// Flip and turn (clockwise) the picture as set up.
fn orient((w, h, px): Rgb, l: Look) -> egui::ColorImage {
    let turns = (l.rotate / 90 % 4) as usize;
    let (ow, oh) = if turns % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![Color32::BLACK; ow * oh];
    for y in 0..h {
        for x in 0..w {
            let sx = if l.flip_h { w - 1 - x } else { x };
            let sy = if l.flip_v { h - 1 - y } else { y };
            let i = (sy * w + sx) * 3;
            // Destination of (x, y) after `turns` quarter turns clockwise.
            let (dx, dy) = match turns {
                1 => (h - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                3 => (y, w - 1 - x),
                _ => (x, y),
            };
            out[dy * ow + dx] = Color32::from_rgb(px[i], px[i + 1], px[i + 2]);
        }
    }
    egui::ColorImage::new([ow, oh], out)
}

/// Sliders for the camera's picture controls (right-click menu and
/// Settings → Camera). Changes go to the camera at once and into `cfg`.
/// Returns true when something changed.
pub(super) fn controls_ui(ui: &mut egui::Ui, cam: &mut Cam, cfg: &mut CameraConfig) -> bool {
    let mut changed = false;
    if !cam.running() {
        ui.label(RichText::new("Open the camera picture (Camera button on the toolbar) to set exposure, focus…").small().color(theme::MUTED()));
        return false;
    }
    if !cam.ctl_note.is_empty() {
        ui.label(RichText::new(&cam.ctl_note).small().color(theme::MUTED()));
    }
    let ctls = cam.controls.clone();
    egui::Grid::new("cam_ctls").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
        for c in &ctls {
            ui.label(c.label);
            let (mut auto, mut v) = (c.auto, c.value);
            ui.add_enabled_ui(!auto, |ui| {
                let s = egui::Slider::new(&mut v, c.min..=c.max).step_by(c.step as f64).clamping(egui::SliderClamping::Always);
                ui.add_sized([200.0, ui.spacing().interact_size.y], s);
            });
            ui.horizontal(|ui| {
                if c.can_auto {
                    ui.checkbox(&mut auto, "auto").on_hover_text("Let the camera set it");
                }
                if ui.small_button("default").on_hover_text(format!("{} (the camera's default)", c.default)).clicked() {
                    v = c.default;
                    auto = c.can_auto;
                }
            });
            ui.end_row();
            if (auto, v) != (c.auto, c.value) {
                cam.set_control(c.key, auto, v);
                cfg.set_control(c.key, auto, v);
                changed = true;
            }
        }
    });
    if ctls.is_empty() && cam.ctl_note.is_empty() {
        ui.label(RichText::new("This camera has no picture controls Windows can set.").small().color(theme::MUTED()));
    }
    changed
}

impl App {
    /// The camera picture is in a side column ("left" / "right"), or None.
    pub(super) fn cam_docked(&self) -> Option<&str> {
        let d = self.cfg.ui.cam_dock.as_str();
        (self.cam.open && self.cfg.camera.enabled && (d == "left" || d == "right")).then_some(d)
    }

    /// Every frame, before the panels: start / stop the reader thread and
    /// take the newest picture.
    pub(super) fn camera_tick(&mut self, ctx: &egui::Context) {
        let cfg = self.cfg.camera.clone();
        if !self.cam.open || !cfg.enabled {
            self.remember_camera(ctx);
            if self.cam.rx.is_some() {
                self.cam.stop_thread();
            }
            return;
        }
        *self.cam.look.lock().unwrap() = Look { flip_h: cfg.flip_h, flip_v: cfg.flip_v, rotate: cfg.rotate };
        if self.cam.device != Some(cfg.device) {
            self.cam.retry_at = None;
            self.cam.start(&cfg);
        }
        // Unplugged / not found: keep trying, so it comes back by itself.
        if let Some(t) = self.cam.retry_at {
            if Instant::now() >= t {
                self.cam.retry_at = None;
                let (status, detail) = (self.cam.status.clone(), self.cam.detail.clone());
                self.cam.start(&cfg);
                self.cam.status = status;
                self.cam.detail = detail;
            } else {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        let mut newest = None;
        if let Some(rx) = &self.cam.rx {
            loop {
                match rx.try_recv() {
                    Ok(Msg::Frame(f)) => newest = Some(f),
                    Ok(Msg::Started(s)) => {
                        self.cam.status = s;
                        self.cam.detail.clear();
                        self.cam.retry_at = None;
                    }
                    Ok(Msg::Failed(e)) => {
                        // One short line; the driver's long text on hover.
                        let short = if e.contains("stopped sending") {
                            "Camera disconnected".to_string()
                        } else if e.contains("not opened") || e.contains("would not start") {
                            "No camera found".to_string()
                        } else {
                            e.chars().take(60).collect()
                        };
                        self.cam.status = short;
                        self.cam.detail = e;
                        self.cam.retry_at = Some(Instant::now() + Duration::from_secs(3));
                    }
                    Ok(Msg::Controls(Ok(c))) => {
                        self.cam.controls = c;
                        self.cam.ctl_note.clear();
                    }
                    Ok(Msg::Controls(Err(e))) => self.cam.ctl_note = e,
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        if let Some(img) = newest {
            self.cam.last_frame = Some(Instant::now());
            match &mut self.cam.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.cam.tex = Some(ctx.load_texture("camera", img, egui::TextureOptions::LINEAR)),
            }
        }
        // Control changes from the right-click menu: saved once the mouse is let go.
        self.remember_camera(ctx);
        if self.cam.dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.cam.dirty = false;
            self.save_cfg();
        }
        ctx.request_repaint_after(Duration::from_millis(60));
    }

    /// Keep the camera's open / window place / zoom for next time (saved
    /// once the mouse is let go).
    fn remember_camera(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let u = &self.cfg.ui;
        let win = self.cam.win_pos.map(|p| [p.x.round(), p.y.round()]).or(u.cam_win);
        if u.cam_open != self.cam.open || u.cam_win != win || u.cam_zoom != self.cam.zoom {
            self.cfg.ui.cam_open = self.cam.open;
            self.cfg.ui.cam_win = win;
            self.cfg.ui.cam_zoom = self.cam.zoom;
            self.save_cfg();
        }
    }

    /// The live picture with the crosshair, as wide as `ui`. Shift+click
    /// moves the crosshair; right-click: picture controls and where the
    /// picture sits.
    fn camera_picture(&mut self, ui: &mut egui::Ui) {
        let cfg = self.cfg.camera.clone();
        let r = ui.add(egui::Label::new(RichText::new(&self.cam.status).small().color(theme::MUTED())).truncate());
        if !self.cam.detail.is_empty() {
            r.on_hover_text(&self.cam.detail);
        }
        let w = ui.available_width().max(120.0);
        let (tw, th) = self.cam.tex.as_ref().map_or((4, 3), |t| (t.resolution()[0], t.resolution()[1]));
        let scale = w / tw as f32;
        let size = Vec2::new(w, th as f32 * scale);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let painter = ui.painter_at(rect);
        // Zoom: show the part of the picture around the crosshair, 1/zoom of
        // it each way (kept inside the picture).
        let zoom = self.cam.zoom.max(1.0);
        let (iw, ih) = (tw as f32, th as f32);
        let cross_img = egui::pos2(iw / 2.0 + cfg.cross_px[0], ih / 2.0 + cfg.cross_px[1]);
        let (vw, vh) = (iw / zoom, ih / zoom);
        let view_min = egui::pos2((cross_img.x - vw / 2.0).clamp(0.0, iw - vw), (cross_img.y - vh / 2.0).clamp(0.0, ih - vh));
        let k = scale * zoom;
        let to_screen = |p: egui::Pos2| rect.min + (p - view_min) * k;
        if let Some(tex) = &self.cam.tex {
            let uv = egui::Rect::from_min_size(egui::pos2(view_min.x / iw, view_min.y / ih), Vec2::new(1.0 / zoom, 1.0 / zoom));
            painter.image(tex.id(), rect, uv, Color32::WHITE);
            // Crosshair: the point straight below the camera.
            let c = to_screen(cross_img);
            let col = Color32::from_rgb(255, 60, 60);
            let s = Stroke::new(1.5, col);
            painter.line_segment([egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)], Stroke::new(1.0, col.gamma_multiply(0.6)));
            painter.line_segment([egui::pos2(c.x, rect.top()), egui::pos2(c.x, rect.bottom())], Stroke::new(1.0, col.gamma_multiply(0.6)));
            painter.line_segment([c - Vec2::new(14.0, 0.0), c + Vec2::new(14.0, 0.0)], s);
            painter.line_segment([c - Vec2::new(0.0, 14.0), c + Vec2::new(0.0, 14.0)], s);
            if cfg.circle_px > 0.0 {
                painter.circle_stroke(c, cfg.circle_px * k, s);
            }
            if zoom > 1.0 {
                painter.text(rect.min + Vec2::new(6.0, 4.0), egui::Align2::LEFT_TOP, format!("{zoom:.0}×"), egui::FontId::proportional(14.0), Color32::WHITE);
            }
            if self.cam.last_frame.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, "no picture", egui::FontId::proportional(16.0), Color32::WHITE);
            }
        } else {
            painter.rect_filled(rect, 4.0, Color32::from_gray(20));
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "No picture", egui::FontId::proportional(14.0), theme::MUTED());
        }
        if resp.clicked() && ui.input(|i| i.modifiers.shift) {
            if let Some(p) = resp.interact_pointer_pos() {
                let img = view_min + (p - rect.min) / k;
                self.cfg.camera.cross_px = [img.x - iw / 2.0, img.y - ih / 2.0];
                self.save_cfg();
            }
        }
        let resp = resp.on_hover_text("Right-click: zoom, exposure, focus… and where the picture sits. Shift+click: put the crosshair here.");
        resp.context_menu(|ui| {
            ui.set_min_width(330.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Zoom").strong());
                for z in [1.0f32, 2.0, 5.0, 10.0] {
                    if ui.selectable_label(zoom == z, format!("{z:.0}×")).on_hover_text("Enlarge the picture around the crosshair").clicked() {
                        self.cam.zoom = z;
                        ui.close();
                    }
                }
            });
            ui.separator();
            ui.label(RichText::new("Picture").strong());
            if controls_ui(ui, &mut self.cam, &mut self.cfg.camera) {
                self.cam.dirty = true;
            }
            ui.separator();
            let dock = self.cfg.ui.cam_dock.clone();
            ui.horizontal(|ui| {
                for (d, name) in [("", "Window"), ("left", "Left column"), ("right", "Right column")] {
                    if ui.selectable_label(dock == d, name).clicked() {
                        self.dock_camera(d, if d.is_empty() { 0 } else { 1 });
                        ui.close();
                    }
                }
            });
            if ui.button("Close the camera").clicked() {
                self.cam.open = false;
                ui.close();
            }
        });
    }

    /// Put the camera picture in a window ("") or a side column at `slot`.
    pub(super) fn dock_camera(&mut self, side: &str, slot: usize) {
        if self.cfg.ui.cam_dock != side || self.cfg.ui.cam_slot != slot {
            self.cfg.ui.cam_dock = side.into();
            self.cfg.ui.cam_slot = slot;
            self.save_cfg();
        }
    }

    /// The camera as a card in a side column. Drag its title to another
    /// place in a column, or off the columns to float it as a window.
    pub(super) fn camera_card(&mut self, ui: &mut egui::Ui) {
        theme::card(ui, "", |ui| {
            let mut float = false;
            ui.horizontal(|ui| {
                let h = ui.add(egui::Label::new(RichText::new("⠿ CAMERA").size(11.5).strong().color(theme::MUTED())).sense(egui::Sense::drag()));
                let h = h.on_hover_text("Drag to move the picture: to another place in a column, or out over the sheet for a window");
                if h.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    self.dock_hint(ui.ctx());
                }
                if h.drag_stopped() {
                    self.drop_camera(ui.ctx());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✕").on_hover_text("Close the camera").clicked() {
                        self.cam.open = false;
                    }
                    if ui.small_button("⇱").on_hover_text("Float as a window").clicked() {
                        float = true;
                    }
                });
            });
            self.camera_picture(ui);
            if float {
                self.cam.float_at = ui.ctx().input(|i| i.pointer.latest_pos()).map(|p| p + Vec2::new(40.0, 0.0));
                self.dock_camera("", 0);
            }
        });
    }

    /// Where a camera picture dropped at the pointer would go: (side, slot),
    /// or None over the sheet.
    fn dock_target(&self, ctx: &egui::Context) -> Option<(&'static str, usize)> {
        let p = ctx.input(|i| i.pointer.latest_pos())?;
        for (side, col) in ["left", "right"].into_iter().zip(&self.dock_cols) {
            if let Some((rect, mids)) = col {
                if rect.contains(p) {
                    return Some((side, mids.iter().filter(|&&m| m < p.y).count()));
                }
            }
        }
        None
    }

    /// While dragging the picture: light up where it would go.
    fn dock_hint(&self, ctx: &egui::Context) {
        let Some((side, slot)) = self.dock_target(ctx) else { return };
        let k = if side == "left" { 0 } else { 1 };
        let Some((rect, mids)) = &self.dock_cols[k] else { return };
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("dock_hint")));
        painter.rect_stroke(*rect, 6.0, Stroke::new(2.0, theme::ACCENT()), egui::StrokeKind::Inside);
        let y = if slot == 0 { rect.top() + 4.0 } else { mids.get(slot - 1).map_or(rect.bottom() - 4.0, |&m| m) };
        let y = match (mids.get(slot.wrapping_sub(1)), mids.get(slot)) {
            (Some(a), Some(b)) => (a + b) / 2.0,
            _ => y,
        };
        painter.line_segment([egui::pos2(rect.left() + 8.0, y), egui::pos2(rect.right() - 8.0, y)], Stroke::new(4.0, theme::ACCENT()));
    }

    /// The picture was let go at the pointer: dock it there, or float it.
    fn drop_camera(&mut self, ctx: &egui::Context) {
        match self.dock_target(ctx) {
            Some((side, slot)) => self.dock_camera(side, slot),
            None => {
                self.cam.float_at = ctx.input(|i| i.pointer.latest_pos());
                self.dock_camera("", 0);
            }
        }
    }

    /// The camera window (when the picture isn't docked in a column).
    pub(super) fn camera_window(&mut self, ctx: &egui::Context) {
        if !self.cam.open || !self.cfg.camera.enabled || self.cam_docked().is_some() {
            self.cam.win_pos = None;
            self.cam.win_drag = false;
            return;
        }
        let mut open = true;
        let mut w = egui::Window::new("Camera").id(egui::Id::NULL.with("camera_window")).open(&mut open).default_width(520.0).resizable(true);
        if let Some(p) = self.cam.float_at.take() {
            w = w.current_pos(p);
        } else if let Some([x, y]) = self.cfg.ui.cam_win {
            // Where it was last time (first frame after start-up).
            w = w.default_pos(egui::pos2(x, y));
        }
        let shown = w.show(ctx, |ui| self.camera_picture(ui));
        if !open {
            self.cam.open = false;
        }
        // Dragged onto a side column: dock it there.
        if let Some(r) = shown {
            let pos = r.response.rect.min;
            let down = ctx.input(|i| i.pointer.primary_down());
            if down && self.cam.win_pos.is_some_and(|p| p != pos) {
                self.cam.win_drag = true;
            }
            if self.cam.win_drag {
                if down {
                    self.dock_hint(ctx);
                } else {
                    self.cam.win_drag = false;
                    if let Some((side, slot)) = self.dock_target(ctx) {
                        self.dock_camera(side, slot);
                    }
                }
            }
            self.cam.win_pos = Some(pos);
        }
    }
}

/// Settings → Camera page.
pub(super) fn settings_page(ui: &mut egui::Ui, c: &mut CameraConfig, cam: &mut Cam) {
    let note = |ui: &mut egui::Ui, t: &str| {
        ui.label(RichText::new(t).small().color(theme::MUTED()));
    };
    ui.checkbox(&mut c.enabled, "Use a top-down camera").on_hover_text(
        "A webcam on the gantry looking straight down. Adds \"Camera\" as a head point (Position card) and a Camera button \
         on the toolbar.",
    );
    ui.add_enabled_ui(c.enabled, |ui| {
        egui::Grid::new("cam").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Camera").on_hover_text("Windows camera number (the first is 1)");
            ui.horizontal(|ui| {
                let sel = cam.found.get(c.device as usize).cloned().unwrap_or(format!("Camera {}", c.device + 1));
                egui::ComboBox::from_id_salt("cam_dev").width(240.0).selected_text(sel).show_ui(ui, |ui| {
                    for (i, n) in cam.found.iter().enumerate() {
                        ui.selectable_value(&mut c.device, i as u32, format!("{} – {n}", i + 1));
                    }
                    if cam.found.is_empty() {
                        for i in 0..4u32 {
                            ui.selectable_value(&mut c.device, i, format!("Camera {}", i + 1));
                        }
                    }
                });
                if ui.button("Look for cameras").clicked() {
                    cam.list();
                }
            });
            ui.end_row();
            ui.label("Offset from the torch X / Y").on_hover_text(
                "From the torch to the point under the crosshair [mm]. Measure it: pick Camera as the head point in the \
                 Position card and use Calibrate (torch on a mark, then jog until the crosshair is on it).",
            );
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut c.offset[0]).speed(0.1).suffix(" mm").max_decimals(2));
                ui.add(egui::DragValue::new(&mut c.offset[1]).speed(0.1).suffix(" mm").max_decimals(2));
            });
            ui.end_row();
            ui.label("Picture zoom").on_hover_text("Enlarge the picture around the crosshair (also on right-click of the picture)");
            ui.horizontal(|ui| {
                let zoom = cam.zoom.max(1.0);
                for z in [1.0f32, 2.0, 5.0, 10.0] {
                    if ui.selectable_label(zoom == z, format!("{z:.0}×")).clicked() {
                        cam.zoom = z;
                    }
                }
            });
            ui.end_row();
            ui.label("Crosshair offset X / Y").on_hover_text(
                "Moves the crosshair from the middle of the picture [picture pixels], so it sits exactly over the point straight \
                 below the lens. Shift+click the picture to set it.",
            );
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut c.cross_px[0]).speed(0.5).suffix(" px"));
                ui.add(egui::DragValue::new(&mut c.cross_px[1]).speed(0.5).suffix(" px"));
                if ui.small_button("centre").clicked() {
                    c.cross_px = [0.0, 0.0];
                }
            });
            ui.end_row();
            ui.label("Circle").on_hover_text("Circle around the crosshair (e.g. the size of a pierce), 0 = none");
            ui.add(egui::DragValue::new(&mut c.circle_px).speed(0.5).range(0.0..=1000.0).suffix(" px"));
            ui.end_row();
            ui.label("Picture");
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.flip_h, "mirror ↔");
                ui.checkbox(&mut c.flip_v, "mirror ↕");
                for r in [0u16, 90, 180, 270] {
                    ui.selectable_value(&mut c.rotate, r, format!("{r}°"));
                }
            })
            .response
            .on_hover_text("Turn / mirror the picture until moving +X moves things the same way as the view of the table");
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Picture controls").strong());
        note(ui, "Exposure, focus, white balance… as the camera offers them; \"auto\" lets the camera decide. Also on the picture's right-click menu.");
        if !cam.running() && ui.button("Open the camera picture").clicked() {
            cam.open = true;
        }
        controls_ui(ui, cam, c);
        ui.add_space(4.0);
        note(ui, "The picture: Camera button on the toolbar. Drag its window onto the left or right column to dock it there.");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orient_turns_clockwise_and_mirrors() {
        // 2×1: red, green.
        let px = vec![255, 0, 0, 0, 255, 0];
        let red = Color32::from_rgb(255, 0, 0);
        let green = Color32::from_rgb(0, 255, 0);
        let t = orient((2, 1, px.clone()), Look { rotate: 90, ..Default::default() });
        assert_eq!(t.resolution(), [1, 2]);
        assert_eq!(t.pixels(), &[red, green][..], "turned clockwise: left goes to the top");
        let m = orient((2, 1, px), Look { flip_h: true, ..Default::default() });
        assert_eq!(m.pixels(), &[green, red][..]);
    }

    #[test]
    fn yuyv_grey_decodes() {
        let (w, h, out) = decode(&[128, 128, 128, 128], 2, 1, nokhwa::utils::FrameFormat::YUYV).unwrap();
        assert_eq!((w, h), (2, 1));
        assert!(out.iter().all(|&v| (125..=135).contains(&v)), "{out:?}");
    }
}
