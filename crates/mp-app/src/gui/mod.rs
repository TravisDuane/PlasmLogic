//! Main window. Layout: toolbar (top), DRO + jog (left), job canvas (centre),
//! parameters + job + run controls (right), status bar (bottom).

mod alerts;
mod bedsize;
mod camctl;
mod camera;
mod canvas;
mod cards;
mod nest;
mod debug;
mod heightmap;
mod i18n;
mod setup;
mod logo;
mod panels;
mod expander_ui;
mod gamepad;
mod select;
mod settings;
mod shots;
mod thc_chart;
mod workspace;
use thc_chart::ThcSample;
pub mod theme;

use crate::machine::{Cmd, Link, Machine, MachineState, RunState};
use eframe::egui;
use mp_core::config::{ConfigError, CutParams, LayerUse, MachineConfig};
use mp_core::geom::{bounds, PathKind, Point, Polyline};
use mp_core::cam::{self, CamOpts, PathEdit, Planned};
use mp_core::{legacy, Job, Op};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn run(open: Vec<PathBuf>) -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("PlasmLogic – build {}", crate::crash::BUILD))
            .with_inner_size([1400.0, 820.0])
            .with_maximized(std::env::var_os("PLASMLOGIC_SHOTS").is_none())
            .with_min_inner_size([1100.0, 700.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(logo::icon())),
        ..Default::default()
    };
    let mut opts = opts;
    if std::env::var_os("PLASMLOGIC_SHOTS").is_some() {
        // Manual screenshots: a fixed size, well off the screen.
        opts.viewport = opts.viewport.with_inner_size([1920.0, 1080.0]).with_position([-20000.0, -20000.0]).with_taskbar(false);
    }
    eframe::run_native("PlasmLogic", opts, Box::new(move |cc| {
        let mut app = App::new(cc);
        if open.is_empty() {
            // The job that was on the sheet when PlasmLogic closed.
            app.restore_last_job();
        }
        for p in &open {
            app.load_file(p);
        }
        Ok(Box::new(app))
    }))
}

/// Where the job's (0,0) sits relative to its outline (MyPlasm's 9 buttons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Anchor {
    AsDrawn,
    Grid(u8, u8), // (col 0..3 left→right, row 0..3 bottom→top)
}

/// One imported file placed on the sheet. Several parts make up the job and
/// are cut in list order.
#[derive(Clone)]
pub struct Part {
    pub name: String,
    pub path: PathBuf,
    pub raw: Vec<Polyline>,
    /// Distinct layer labels in file order.
    pub layers: Vec<String>,
    /// User overrides per raw path index; points are in raw drawing units.
    pub edits: HashMap<usize, PathEdit>,
    pub scale: f64,
    /// Extra scale of the drawing's Y (1 = same as X): width / height set
    /// on their own with the ratio unlocked.
    pub stretch: f64,
    /// Rotation in degrees, counter-clockwise (applied after the mirror).
    pub rotate: f64,
    /// Mirrored left↔right (applied before the rotation).
    pub mirror: bool,
    /// Which point of the part `place` refers to.
    pub anchor: Anchor,
    /// Work coordinates of the anchor point.
    pub place: Point,
    /// Anchor point in scaled drawing coordinates (derived).
    pub shift: Point,
    /// Work-space bounding box of the drawing (derived; leads not included).
    pub bbox: (Point, Point),
    /// Parts with the same group number are selected and moved together.
    pub group: Option<u32>,
}

impl Part {
    /// Drawing point (raw units) → work coordinates.
    pub fn to_work(&self, q: Point) -> Point {
        let l = self.shape(q);
        Point::new(l.x - self.shift.x + self.place.x, l.y - self.shift.y + self.place.y)
    }
    /// Work coordinates → drawing point (raw units).
    pub fn to_raw(&self, p: Point) -> Point {
        self.unshape(Point::new(p.x - self.place.x + self.shift.x, p.y - self.place.y + self.shift.y))
    }
    /// Raw drawing point → mirrored, rotated and scaled drawing point
    /// (before placement).
    pub fn shape(&self, q: Point) -> Point {
        let x = if self.mirror { -q.x } else { q.x };
        let y = q.y * self.stretch;
        let (s, c) = self.rotate.to_radians().sin_cos();
        Point::new((x * c - y * s) * self.scale, (x * s + y * c) * self.scale)
    }
    /// Inverse of [`Part::shape`].
    pub fn unshape(&self, l: Point) -> Point {
        let (x, y) = (l.x / self.scale, l.y / self.scale);
        let (s, c) = self.rotate.to_radians().sin_cos();
        let (rx, ry) = (x * c + y * s, -x * s + y * c);
        Point::new(if self.mirror { -rx } else { rx }, ry / self.stretch)
    }
}

/// The combined job: every part in cut order, in work coordinates.
pub struct LoadedJob {
    pub name: String,
    /// Distinct layer labels over all parts.
    pub layers: Vec<String>,
    /// Drawing as it will be used (scaled, placed, layer-filtered).
    pub drawn: Vec<Polyline>,
    /// Part index of each `drawn` path.
    pub drawn_owner: Vec<usize>,
    /// Cut plan, same order as `job.paths`.
    pub cam: Vec<Planned>,
    /// Paths set to "Ignore": (part, raw path index, the line in work coordinates).
    pub ignored: Vec<(usize, usize, Polyline)>,
    /// Paths on layers that are Off (or a head that is off): (part, raw
    /// path index, the line in work coordinates). Drawn grey, not cut.
    pub off: Vec<(usize, usize, Polyline)>,
    /// Part index of each `cam` / `job.paths` entry.
    pub owner: Vec<usize>,
    /// Bounding box of all parts (leads not included).
    pub bbox: (Point, Point),
    pub job: Job,
    pub ops: Vec<Op>,
    pub path_op_start: Vec<usize>,
    pub path_cut_start: Vec<usize>,
    pub size: (f64, f64),
    pub cut_len: f64,
    pub rapid_len: f64,
    pub pierces: usize,
    pub est: Duration,
}

/// Tabs of the lower right card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideTab {
    Job,
    CutPath,
    Layers,
}

/// Which head point the position readout, Zero XY and "go to" refer to.
/// Laser pointer and scribe sit at a fixed offset from the torch
/// (Settings → Functions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Torch,
    Laser,
    Scribe,
    /// Marker pen head.
    Marker,
    /// Top-down webcam crosshair (Settings → Camera).
    Camera,
}

impl Tool {
    pub const ALL: [Tool; 5] = [Tool::Torch, Tool::Laser, Tool::Scribe, Tool::Marker, Tool::Camera];
    pub fn label(self) -> &'static str {
        match self {
            Tool::Torch => "Torch",
            Tool::Laser => "Laser",
            Tool::Scribe => "Scribe",
            Tool::Marker => "Marker",
            Tool::Camera => "Camera",
        }
    }
    /// Back from a saved label (`UiPrefs`); unknown → None.
    pub fn from_label(s: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.label() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JogStep {
    Continuous,
    Step(f64),
}

pub struct View {
    pub center: Point,
    pub scale: f32, // px per mm
    pub needs_fit: bool,
    /// Keep refitting on resize until the user zooms or pans.
    pub auto_fit: bool,
    pub last_size: eframe::egui::Vec2,
}

/// Part of a macro that has Home steps.
enum MacroPart {
    Steps(Vec<mp_core::config::MacroStep>),
    Home(Vec<mp_core::config::Axis>),
}

/// A macro with Home steps running part by part.
struct MacroRun {
    name: String,
    parts: std::collections::VecDeque<MacroPart>,
    /// The part sent: when, seen running yet, the homing count before a
    /// Home part, and the STOP and popup counts then.
    waiting: Option<(std::time::Instant, bool, Option<u32>, u64, u64)>,
}

pub struct App {
    machine: Machine,
    st: MachineState,
    cfg: MachineConfig,
    cfg_path: PathBuf,
    params: CutParams,
    presets: Vec<CutParams>,
    preset_dir: PathBuf,
    /// The cut settings as last saved to last_cut.toml (remembered between runs).
    params_saved: CutParams,
    /// Combined job built from `parts` (None when there are no parts).
    job: Option<LoadedJob>,
    parts: Vec<Part>,
    /// Selected part (scale/anchor/position controls act on it).
    sel: usize,
    /// Further selected parts (Shift-click, Ctrl+A); moved, copied and
    /// deleted together with `sel`. See select.rs.
    picked: std::collections::BTreeSet<usize>,
    /// Nothing selected (a click on empty sheet).
    desel: bool,
    /// Simulation: cut over an uneven plate; THC history for the chart.
    sim_plate: bool,
    /// Torch height card: eased XY (the readout jumps once per poll) and
    /// the direction of travel, so the plate slides by smoothly.
    anim_xy: Option<[f64; 2]>,
    anim_dir: [f64; 2],
    anim_t: f64,
    thc_hist: std::collections::VecDeque<ThcSample>,
    /// Gamepad jogging (gamepad.rs).
    pad: gamepad::Pad,
    /// The jog wheel pendant, read on its own (Settings → Jog wheel).
    wheel_pad: gamepad::Pad,
    /// Parts copied with Ctrl+C / Ctrl+X.
    clipboard: Vec<Part>,
    /// Earlier part layouts for Ctrl+Z / Ctrl+Y: (parts, sel).
    undo: Vec<(Vec<Part>, usize)>,
    redo: Vec<(Vec<Part>, usize)>,
    /// Part being dragged in the view and its offset so far [mm].
    drag_part: Option<(usize, Point)>,
    tool: Tool,
    /// Torch position remembered for offset calibration.
    calib_mark: Option<[f64; 2]>,
    work_offset: [f64; 3],
    view: View,
    jog_step: JogStep,
    jog_pct: f32,
    jog_held: Option<[i8; 3]>,
    /// The held jog came from the keyboard (arrow / Page keys).
    key_jog: bool,
    /// Torch output held on by the torch key.
    key_torch: Option<u8>,
    /// Each key action's keys held last frame (gives the press for steps).
    keys_prev: [bool; 7],
    /// Head whose offset is being calibrated (its own window).
    calib_tool: Option<Tool>,
    /// Height map (touch-off grid), its window, a probe run of it, and
    /// whether the machine has it yet.
    hmap: Option<mp_core::heightmap::HeightMap>,
    hmap_open: bool,
    hmap_run: Option<heightmap::MapRun>,
    hmap_sent: bool,
    /// First-run setup window.
    setup: Option<setup::Setup>,
    /// Closing PlasmLogic while the machine runs: asked first, then allowed.
    close_ask: bool,
    close_ok: bool,
    /// Expander port last given to the machine (Settings tries it before Save).
    exp_port_sent: (Option<(bool, String, u32)>, Instant),
    /// Widget with keyboard focus last frame (arrow keys scroll to the next).
    last_focus: Option<egui::Id>,
    /// Buttons to show pressed for a moment (id, when).
    flashes: Vec<(String, std::time::Instant)>,
    /// The "New layer" window.
    pub layer_new: Option<canvas::LayerNew>,
    /// Work coordinate being typed (axis, text).
    dro_edit: Option<(usize, String)>,
    /// Go to window: work X, Y, Z as typed (empty = stay).
    goto_win: Option<([String; 3], String)>,
    /// A macro with Home steps, part by part.
    macro_parts: Option<MacroRun>,
    /// Last homing seen (MachineState::home_seq).
    home_seq_seen: u32,
    /// Button card being edited.
    card_edit: Option<u32>,
    /// Auto nesting window.
    pub nest: nest::NestUi,
    jog_by_pointer: bool,
    start_path: usize,
    /// Paths to cut, like pages to print ("1-5, 7, 10"; empty = all).
    path_range: String,
    /// Running only some paths: (first op, end op) of each path in the ops
    /// sent (None = the whole job's ops).
    pub run_spans: Option<Vec<Option<(usize, usize)>>>,
    /// The machine's current / last run is the loaded job (not a macro,
    /// trace, park or probe): only then is the job coloured by progress.
    pub run_is_job: bool,
    /// Number of ops in the job run sent last: another program (go-to,
    /// park, probe) has a different count, so its progress is not the job's.
    pub run_total: usize,
    /// Paths outside their head's reach: asked before a job starts.
    pub area_ask: Option<Vec<usize>>,
    pub area_checked: bool,
    /// Shift+drag on the sheet: where the selection box started (machine mm).
    pub box_from: Option<Point>,
    /// Width / height of a part change together (padlock, Job tab).
    pub ratio_lock: bool,
    /// Built-in machine warning shown (title, text) and the last one seen.
    notice_open: Option<(String, String)>,
    /// RESUME pressed after a pause mid-cut: asking where to carry on.
    resume_ask: bool,
    notice_seen: u64,
    /// Last THC target learned from the arc that was put in the target box.
    thc_learned_seen: u64,
    /// Material corners marked with M (machine mm of the snap head).
    pub material_pts: Vec<Point>,
    /// "Find max bed size" window open (the travel_seq when it started).
    bed_win: Option<u64>,
    /// The workspace as last written to last_job.mpw (to write only changes).
    saved_ws: Option<String>,
    ws_checked: Instant,
    /// Canvas clicks set pierce points.
    pick_pierce: bool,
    side_tab: SideTab,
    /// What each drawing layer is used for (kept between files).
    layer_use: HashMap<String, LayerUse>,
    sim_speed: f64,
    settings: Option<settings::Draft>,
    show_log: bool,
    toast: Option<(String, Instant)>,
    new_preset_name: String,
    /// Last input request (MachineState::input_seq) acted on.
    input_seen: u64,
    /// Head point that parts snap to (torch or laser pointer).
    pub snap_head: Tool,
    autorun_done: bool,
    /// Manual screenshots (PLASMLOGIC_SHOTS), simulation only.
    shots: Option<shots::Shots>,
    shots_setup: usize,
    /// Home pressed with "Homing switches fitted" off: these axes wait for an answer.
    ask_switches: Option<Vec<mp_core::config::Axis>>,
    /// Newest machine log line already looked at (for toasts).
    last_log_seen: Option<String>,
    /// Machine Z of the material top from the last probe (job or Probe button).
    material_z: Option<f64>,
    /// Torch view: the last probe is newer than the last work Z 0 change
    /// (so the plate is drawn where it found it), and work Z 0 seen then.
    plate_from_probe: bool,
    last_work0: f64,
    /// Last probe (MachineState::probe_seq) looked at; a Probe-button probe
    /// also sets work Z 0 on the material.
    probe_seen: u64,
    probe_manual: Option<bool>,
    /// Warning screens shown (MachineState::warn_seq) and open now.
    warn_seen: u64,
    warn_open: Vec<usize>,
    /// The warning screen on top and since when (beep once, close by itself).
    warn_shown: Option<(usize, std::time::Instant)>,
    /// Warning screens being tried from the (unsaved) Settings window.
    preview_warnings: Option<Vec<mp_core::config::WarningScreen>>,
    /// Jog wheel: where the wheel has asked the head to go (gamepad.rs).
    pub wheel: gamepad::Wheel,
    /// Webcam view (camera.rs).
    cam: camera::Cam,
    /// Side columns as drawn last: visible rect and the middle (screen y)
    /// of each card, for docking the camera picture.
    dock_cols: [Option<(egui::Rect, Vec<f32>)>; 2],
}

fn data_dir() -> PathBuf {
    crate::crash::data_dir()
}

/// Look for the original MyPlasm `store` folder (for presets).
fn find_legacy_store() -> Option<PathBuf> {
    find_legacy_stores().into_iter().next()
}

/// Every MyPlasm `store` folder on this PC: next to us (dev layout), the
/// installer's folder (registry), the usual install places, and Windows'
/// VirtualStore copy (MyPlasm writes inside Program Files, so Windows may
/// keep its saved materials there instead). The VirtualStore copy first.
fn find_legacy_stores() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![];
    let mut add = |p: PathBuf| {
        if p.is_dir() && !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    let mut installs: Vec<PathBuf> = vec![];
    for s in [std::env::current_dir().ok(), std::env::current_exe().ok()].into_iter().flatten() {
        for a in s.ancestors() {
            installs.push(a.join("MyPlasmCNC"));
        }
    }
    installs.extend(registry_installs());
    for pf in ["C:\\Program Files (x86)", "C:\\Program Files"] {
        installs.push(PathBuf::from(pf).join("MyPlasmCNC"));
    }
    for d in 'C'..='H' {
        installs.push(PathBuf::from(format!("{d}:\\MyPlasmCNC")));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        for i in &installs {
            // C:\Program Files (x86)\X -> %LOCALAPPDATA%\VirtualStore\Program Files (x86)\X
            if let Ok(rest) = i.strip_prefix("C:\\") {
                add(local.join("VirtualStore").join(rest).join("store"));
            }
        }
    }
    for i in installs {
        add(i.join("store"));
    }
    dirs
}

/// MyPlasm's install folder from its uninstall entry (Inno Setup).
fn registry_installs() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut out = vec![];
        for key in [
            "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            "HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        ] {
            let Ok(o) = std::process::Command::new("reg").args(["query", key, "/s", "/f", "MyPlasm"]).creation_flags(0x0800_0000).output() else { continue };
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let l = line.trim();
                if let Some(v) = l.strip_prefix("InstallLocation").and_then(|r| r.trim_start().strip_prefix("REG_SZ")) {
                    let p = PathBuf::from(v.trim());
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }
    #[cfg(not(windows))]
    vec![]
}

/// First run: copy MyPlasm's materials (`store\par_*`) into ours. Returns
/// what was done, for the setup window.
fn import_myplasm_materials(preset_dir: &Path) -> Option<String> {
    let stores = find_legacy_stores();
    let first = stores.first()?.clone();
    let _ = std::fs::create_dir_all(preset_dir);
    let mut n = 0;
    for store in &stores {
        let Ok(rd) = std::fs::read_dir(store) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with("par_") {
                continue;
            }
            let Ok(p) = legacy::read_par_file(&e.path()) else { continue };
            let file: String = p.name.chars().map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
            let to = preset_dir.join(format!("{file}.toml"));
            if !to.exists() && p.save(&to).is_ok() {
                n += 1;
            }
        }
    }
    crate::crash::log_to_file(&format!("MyPlasm materials: {n} copied from {}", first.display()));
    Some(if n == 0 { format!("MyPlasm found ({}): no materials to copy.", first.display()) } else { format!("{n} materials copied from MyPlasm ({}).", first.display()) })
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let dir = data_dir();
        crate::crash::install(&dir);
        let cfg_path = dir.join("machine.toml");
        // A file that does not parse would silently fall back to defaults
        // (motion locked, factory axes): say so instead.
        let (mut cfg, cfg_err) = match MachineConfig::load(&cfg_path) {
            Ok(c) => (c, None),
            Err(ConfigError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => (MachineConfig::default(), None),
            Err(e) => (MachineConfig::default(), Some(format!("Could not read {}: {e} – using defaults", cfg_path.display()))),
        };
        // First use: the ready-made "check the settings before the first
        // job" rule is there from the start (once; deleting it is kept).
        if !cfg.ui.first_job_check && cfg_err.is_none() {
            cfg.add_first_job_check();
            cfg.ui.first_job_check = true;
            let _ = cfg.save(&cfg_path);
        }
        // The Height map card goes into a layout made before it existed (once).
        if !cfg.ui.map_card && cfg_err.is_none() {
            cfg.ui.map_card = true;
            let u = &mut cfg.ui;
            if !(u.left_cards.is_empty() && u.right_cards.is_empty()) && !u.left_cards.iter().chain(&u.right_cards).any(|k| k == "map") {
                let col = if u.right_cards.iter().any(|k| k == "torch") { &mut u.right_cards } else { &mut u.left_cards };
                let at = col.iter().position(|k| k == "torch").map_or(col.len(), |i| i + 1);
                col.insert(at, "map".into());
            }
            let _ = cfg.save(&cfg_path);
        }
        theme::apply(&cc.egui_ctx, &cfg.theme);
        let ctx = cc.egui_ctx.clone();
        let machine = Machine::spawn_with(cfg.clone(), Some(data_dir().join("position.toml")), move || ctx.request_repaint());
        crate::crash::set_stop(machine.sender());
        let slats = cfg.z.soft_min;
        let first_run = !cfg.ui.setup_done;
        i18n::set(&cfg.language);
        theme::load_fonts(&cc.egui_ctx, i18n::is_cjk());
        let mut app = Self {
            machine,
            st: MachineState::default(),
            cfg,
            cfg_path,
            params: CutParams::default(),
            presets: vec![],
            preset_dir: dir.join("materials"),
            params_saved: CutParams::default(),
            job: None,
            parts: vec![],
            sel: 0,
            picked: Default::default(),
            desel: false,
            sim_plate: false,
            anim_xy: None,
            anim_dir: [1.0, 0.0],
            anim_t: 0.0,
            thc_hist: Default::default(),
            pad: gamepad::Pad::new(),
            wheel_pad: gamepad::Pad::new(),
            clipboard: vec![],
            undo: vec![],
            redo: vec![],
            drag_part: None,
            tool: Tool::Torch,
            calib_mark: None,
            // Work Z 0 on the slats until the plate is probed or zeroed.
            work_offset: [0.0, 0.0, slats],
            view: View { center: Point::new(600.0, 600.0), scale: 0.5, needs_fit: true, auto_fit: true, last_size: egui::Vec2::ZERO },
            jog_step: JogStep::Continuous,
            jog_pct: 100.0,
            jog_held: None,
            key_jog: false,
            key_torch: None,
            keys_prev: [false; 7],
            calib_tool: None,
            hmap: Self::load_hmap(),
            hmap_open: false,
            hmap_run: None,
            hmap_sent: false,
            setup: None,
            close_ask: false,
            close_ok: false,
            exp_port_sent: (None, Instant::now()),
            last_focus: None,
            flashes: vec![],
            layer_new: None,
            dro_edit: None,
            goto_win: None,
            macro_parts: None,
            home_seq_seen: 0,
            card_edit: None,
            nest: Default::default(),
            jog_by_pointer: false,
            start_path: 0,
            path_range: String::new(),
            run_spans: None,
            run_is_job: false,
            run_total: 0,
            area_ask: None,
            area_checked: false,
            box_from: None,
            ratio_lock: true,
            notice_open: None,
            resume_ask: false,
            notice_seen: 0,
            thc_learned_seen: 0,
            material_pts: vec![],
            bed_win: None,
            saved_ws: None,
            ws_checked: Instant::now(),
            pick_pierce: false,
            side_tab: SideTab::Job,
            layer_use: HashMap::new(),
            sim_speed: 1.0,
            settings: None,
            show_log: false,
            toast: None,
            new_preset_name: String::new(),
            input_seen: 0,
            snap_head: Tool::Torch,
            autorun_done: false,
            shots: shots::Shots::from_env(),
            shots_setup: usize::MAX,
            ask_switches: None,
            last_log_seen: None,
            material_z: None,
            plate_from_probe: false,
            last_work0: f64::NAN,
            probe_seen: 0,
            probe_manual: None,
            warn_seen: 0,
            warn_open: vec![],
            warn_shown: None,
            preview_warnings: None,
            wheel: Default::default(),
            cam: camera::Cam::default(),
            dock_cols: [None, None],
        };
        if first_run && app.shots.is_none() {
            let mut s = setup::Setup::new(&app.cfg);
            s.imported = import_myplasm_materials(&app.preset_dir);
            app.reload_presets();
            app.setup = Some(s);
        }
        if let Some(e) = cfg_err {
            app.toast(e);
        }
        // Head choices made last time.
        app.snap_head = Tool::from_label(&app.cfg.ui.snap_head).unwrap_or(Tool::Torch);
        app.tool = Tool::from_label(&app.cfg.ui.head_point).unwrap_or(Tool::Torch);
        // The camera picture as it was left (open, docked / window, zoom).
        app.cam.open = app.cfg.ui.cam_open && app.cfg.camera.enabled;
        app.cam.zoom = app.cfg.ui.cam_zoom;
        app.reload_presets();
        // The cut settings used last time (leads, kerf offset, speeds...),
        // else the first preset.
        match CutParams::load(&app.last_cut_path()) {
            Ok(p) => app.params = p,
            Err(_) => {
                if let Some(p) = app.presets.first() {
                    app.params = p.clone();
                }
            }
        }
        app.params_saved = app.params.clone();
        app.carry_over_kerf_and_thc();
        // Development aid for screenshots: open the settings at a tab.
        if let Some(t) = std::env::var_os("PLASMLOGIC_OPEN_SETTINGS") {
            let mut d = settings::Draft::new(app.cfg.clone());
            d.tab = match t.to_string_lossy().as_ref() {
                "electronics" => settings::Tab::Electronics,
                "functions" => settings::Tab::Functions,
                "io" => settings::Tab::Io,
                "software" => settings::Tab::Software,
                "fkeys" => settings::Tab::FKeys,
                "logic" => settings::Tab::Logic,
                "gamepad" => settings::Tab::Gamepad,
                "camera" => settings::Tab::Camera,
                "limits" => settings::Tab::Limits,
                "expander" => settings::Tab::Expander,
                _ => settings::Tab::Machine,
            };
            app.settings = Some(d);
        }
        app.machine.send(Cmd::SimSpeed(app.sim_speed));
        app
    }

    /// Kerf width and THC used to be per material. The first time this
    /// version runs (machine.toml has no kerf yet), take them from the
    /// presets once.
    fn carry_over_kerf_and_thc(&mut self) {
        let text = std::fs::read_to_string(&self.cfg_path).unwrap_or_default();
        let Ok(t) = text.parse::<toml::Table>() else { return };
        if t.contains_key("kerf") || text.is_empty() {
            return;
        }
        let from = self.presets.iter().find(|p| p.old_kerf.is_some()).cloned();
        if let Some(p) = &from {
            self.cfg.kerf = p.old_kerf.unwrap_or(self.cfg.kerf);
            self.cfg.thc.enabled = p.old_thc_enabled.unwrap_or(self.cfg.thc.enabled);
            self.cfg.thc.target_volts = p.old_thc_voltage.unwrap_or(self.cfg.thc.target_volts);
            self.toast(format!(
                "Kerf ({:.2} mm) and THC ({}, {:.0} V) are now machine settings – taken from \"{}\"",
                self.cfg.kerf,
                if self.cfg.thc.enabled { "on" } else { "off" },
                self.cfg.thc.target_volts,
                p.name
            ));
        }
        self.save_cfg();
    }

    fn last_cut_path(&self) -> PathBuf {
        self.preset_dir.parent().map_or_else(|| PathBuf::from("last_cut.toml"), |d| d.join("last_cut.toml"))
    }

    /// Keep the cut settings for next time (whenever they change).
    pub(super) fn remember_params(&mut self) {
        if self.params == self.params_saved {
            return;
        }
        let path = self.last_cut_path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if self.params.save(&path).is_ok() {
            self.params_saved = self.params.clone();
        }
    }

    fn reload_presets(&mut self) {
        let mut out = vec![CutParams::default()];
        if let Ok(rd) = std::fs::read_dir(&self.preset_dir) {
            for e in rd.flatten() {
                if e.path().extension().is_some_and(|x| x == "toml") {
                    if let Ok(p) = CutParams::load(&e.path()) {
                        out.push(p);
                    }
                }
            }
        }
        if let Some(store) = find_legacy_store() {
            if let Ok(rd) = std::fs::read_dir(store) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.starts_with("par_") {
                        if let Ok(mut p) = legacy::read_par_file(&e.path()) {
                            if !out.iter().any(|q| q.name == p.name) {
                                p.name = format!("{} (MyPlasm)", p.name);
                                out.push(p);
                            }
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        self.presets = out;
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub fn offline(&self) -> bool {
        !matches!(self.st.link, Link::Connected { .. })
    }

    pub fn busy(&self) -> bool {
        matches!(self.st.run, RunState::Running | RunState::Paused | RunState::Homing)
    }

    // ---------- job handling ----------

    fn open_dialog(&mut self) {
        let mut d = rfd::FileDialog::new()
            .add_filter("Drawings & G-code", &["dxf", "plt", "hpgl", "tap", "nc", "ngc", "gcode", "2d"])
            .add_filter("All files", &["*"]);
        if let Some(store) = find_legacy_store() {
            if let Some(ex) = store.parent().map(|p| p.join("example")) {
                d = d.set_directory(ex);
            }
        }
        for p in d.pick_files().unwrap_or_default() {
            self.load_file(&p);
        }
    }

    pub fn load_file(&mut self, path: &Path) {
        match mp_import::import_file(path) {
            Ok(raw) if !raw.is_empty() => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.start_path = 0;
                let mut layers: Vec<String> = vec![];
                for p in &raw {
                    if !layers.contains(&p.layer) {
                        layers.push(p.layer.clone());
                    }
                }
                // First part: its bottom-left corner where the snap head
                // (torch or laser) points. Further parts go next to the others.
                let place = match self.job.as_ref().map(|j| j.bbox) {
                    None => self.snap_point(),
                    Some((lo, hi)) => {
                        let gap = 10.0;
                        let right = Point::new(hi.x + gap, lo.y);
                        let (bx_max, _) = (self.cfg.x.soft_max - self.work_offset[0], 0.0);
                        let size = bounds(raw.iter().flat_map(|p| p.pts.iter().copied())).map(|(a, b)| b.x - a.x).unwrap_or(0.0);
                        if right.x + size <= bx_max { right } else { Point::new(lo.x, hi.y + gap) }
                    }
                };
                self.snapshot();
                self.picked.clear();
                self.parts.push(Part {
                    name: name.clone(),
                    path: path.to_path_buf(),
                    raw,
                    layers,
                    edits: HashMap::new(),
                    scale: 1.0,
                    stretch: 1.0,
                    rotate: 0.0,
                    mirror: false,
                    anchor: Anchor::Grid(0, 0),
                    place,
                    shift: Point::default(),
                    bbox: Default::default(),
                    group: None,
                });
                self.sel = self.parts.len() - 1;
                self.desel = false;
                self.rebuild_job();
                self.view.needs_fit = true;
                self.toast(if self.parts.len() > 1 { format!("Added {name} (part {})", self.parts.len()) } else { format!("Loaded {name}") });
            }
            Ok(_) => self.toast("File contains no geometry"),
            Err(e) => self.toast(format!("Import failed: {e}")),
        }
    }

    /// Re-plan the job after any change to geometry, scale, origin or parameters.
    pub fn rebuild_job(&mut self) {
        self.remember_params();
        if self.parts.is_empty() {
            self.job = None;
            self.sel = 0;
            self.picked.clear();
            return;
        }
        self.sel = self.sel.min(self.parts.len() - 1);
        let n = self.parts.len();
        let sel = self.sel;
        self.picked.retain(|&k| k < n && k != sel);
        let opts = CamOpts {
            lead_in: self.params.lead_in,
            lead_out: self.params.lead_out,
            auto_direction: self.params.auto_direction,
            kerf_offset: if self.params.kerf_comp { self.cfg.kerf / 2.0 } else { 0.0 },
        };
        let mut drawn = vec![];
        let mut drawn_owner = vec![];
        let mut planned_all = vec![];
        let mut owner = vec![];
        let mut ignored = vec![];
        let mut off_all = vec![];
        let mut layers: Vec<String> = vec![];
        for (pi, part) in self.parts.iter_mut().enumerate() {
            for l in &part.layers {
                if !layers.contains(l) {
                    layers.push(l.clone());
                }
            }
            // Layer filter: drop "Off" layers, mark "Marker" layers. `idx`
            // maps back to the raw path index (edits are keyed by it).
            let mut paths = vec![];
            let mut idx = vec![];
            let mut off: Vec<(usize, Polyline)> = vec![];
            for (i, p) in part.raw.iter().enumerate() {
                let default = match p.kind {
                    PathKind::Mark => LayerUse::Mark,
                    PathKind::Pen => LayerUse::Pen,
                    _ => LayerUse::Cut,
                };
                // A head that is switched off: its layers are left out.
                let kind = match self.layer_use.get(&p.layer).copied().unwrap_or(default) {
                    LayerUse::Cut => Some(PathKind::Cut),
                    LayerUse::Mark if self.cfg.functions.scriber_enabled => Some(PathKind::Mark),
                    LayerUse::Pen if self.cfg.functions.marker_enabled => Some(PathKind::Pen),
                    LayerUse::Skip | LayerUse::Mark | LayerUse::Pen => None,
                };
                let Some(kind) = kind else {
                    let mut q = p.clone();
                    q.transform(|q| part.shape(q));
                    off.push((i, q));
                    continue;
                };
                let mut q = p.clone();
                q.kind = kind;
                q.transform(|q| part.shape(q));
                if part.mirror && q.is_closed(1e-6) {
                    // A mirror flips every path's direction; put it back so
                    // climb / conventional and the hole sides stay the same.
                    q.pts.reverse();
                }
                paths.push(q);
                idx.push(i);
            }
            let Some((lo, hi)) = bounds(paths.iter().flat_map(|p| p.pts.iter().copied()))
                .or_else(|| bounds(part.raw.iter().flat_map(|p| p.pts.iter().map(|&q| part.shape(q)))))
            else {
                continue;
            };
            // The anchor goes by every line of the part, whatever its layer
            // does: switching a layer off (or to a head that is off) must not
            // move the part.
            let (alo, ahi) = bounds(part.raw.iter().flat_map(|p| p.pts.iter().map(|&q| part.shape(q)))).unwrap_or((lo, hi));
            part.shift = match part.anchor {
                Anchor::AsDrawn => Point::new(0.0, 0.0),
                Anchor::Grid(c, r) => Point::new(alo.x + (ahi.x - alo.x) * c as f64 / 2.0, alo.y + (ahi.y - alo.y) * r as f64 / 2.0),
            };
            let (dx, dy) = (part.place.x - part.shift.x, part.place.y - part.shift.y);
            part.bbox = (Point::new(lo.x + dx, lo.y + dy), Point::new(hi.x + dx, hi.y + dy));
            for p in &mut paths {
                p.transform(|q| Point::new(q.x + dx, q.y + dy));
            }
            for (i, mut q) in off {
                q.transform(|q| Point::new(q.x + dx, q.y + dy));
                off_all.push((pi, i, q));
            }
            let edits: HashMap<usize, PathEdit> = idx
                .iter()
                .enumerate()
                .filter_map(|(k, raw_i)| part.edits.get(raw_i).map(|e| (k, e)))
                .map(|(k, e)| (k, PathEdit { start: e.start.map(|q| part.to_work(q)), ..*e }))
                .collect();
            // Each part is planned on its own: holes only nest in their own part.
            let planned = cam::plan(&paths, &edits, &opts);
            let mut planned = cam::small_holes(
                planned,
                &paths,
                self.params.small_hole_size,
                self.params.small_hole_mode,
                self.params.small_hole_round_only,
            );
            cam::flag_tight_holes(&mut planned, &paths, self.cfg.kerf);
            for p in &mut planned {
                p.src = idx[p.src];
            }
            // Ignored paths: kept for nesting (a hole stays a hole), not cut.
            planned.retain(|p| {
                let skip = part.edits.get(&p.src).is_some_and(|e| e.skip);
                if skip {
                    ignored.push((pi, p.src, p.contour.clone()));
                }
                !skip
            });
            owner.extend(std::iter::repeat_n(pi, planned.len()));
            planned_all.extend(planned);
            drawn_owner.extend(std::iter::repeat_n(pi, paths.len()));
            drawn.extend(paths);
        }
        let Some((lo, hi)) = bounds(self.parts.iter().flat_map(|p| [p.bbox.0, p.bbox.1])) else { return };
        let name = if self.parts.len() == 1 { self.parts[0].name.clone() } else { format!("{} parts", self.parts.len()) };
        let planned = planned_all;
        let job = cam::to_job(&planned, self.params.run_on);
        let ops = job.to_ops(&self.cfg, &self.params);
        let j = self.job.get_or_insert_with(|| LoadedJob {
            name: String::new(),
            layers: vec![],
            drawn: vec![],
            drawn_owner: vec![],
            cam: vec![],
            ignored: vec![],
            off: vec![],
            owner: vec![],
            bbox: Default::default(),
            job: Job::default(),
            ops: vec![],
            path_op_start: vec![],
            path_cut_start: vec![],
            size: (0.0, 0.0),
            cut_len: 0.0,
            rapid_len: 0.0,
            pierces: 0,
            est: Duration::ZERO,
        });
        j.name = name;
        j.layers = layers;
        j.drawn = drawn;
        j.drawn_owner = drawn_owner;
        j.cam = planned;
        j.ignored = ignored;
        j.off = off_all;
        j.owner = owner;
        j.bbox = (lo, hi);

        let mut path_op_start = vec![];
        let mut path_cut_start = vec![];
        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::PathStart { .. } => {
                    path_op_start.push(i);
                    path_cut_start.push(usize::MAX);
                }
                Op::Cut { .. } => {
                    if let Some(c) = path_cut_start.last_mut() {
                        if *c == usize::MAX {
                            *c = i;
                        }
                    }
                }
                _ => {}
            }
        }
        // Estimate time and lengths by walking the ops.
        let (mut pos, mut z) = (Point::new(0.0, 0.0), self.params.floating_height);
        let (mut cut_len, mut rapid_len, mut secs) = (0.0, 0.0, 0.0);
        for op in &ops {
            match *op {
                Op::Rapid(p) | Op::RapidAbs(p) => {
                    let d = pos.dist(p);
                    rapid_len += d;
                    secs += d / self.cfg.x.max_speed * 60.0;
                    pos = p;
                }
                Op::Cut { to, feed, .. } => {
                    let d = pos.dist(to);
                    cut_len += d;
                    secs += d / feed.max(1.0) * 60.0;
                    pos = to;
                }
                Op::Z { height, feed } => {
                    secs += (height - z).abs() / feed.max(1.0) * 60.0;
                    z = height;
                }
                Op::ZAtLeast { height, feed } if height > z => {
                    secs += (height - z) / feed.max(1.0) * 60.0;
                    z = height;
                }
                Op::Dwell { ms } => secs += ms as f64 / 1000.0,
                _ => {}
            }
        }
        j.size = (hi.x - lo.x, hi.y - lo.y);
        j.pierces = ops.iter().filter(|o| matches!(o, Op::TorchOn { .. })).count();
        j.cut_len = cut_len;
        j.rapid_len = rapid_len;
        j.est = Duration::from_secs_f64(secs);
        j.job = job;
        j.ops = ops;
        j.path_op_start = path_op_start;
        j.path_cut_start = path_cut_start;
        self.start_path = self.start_path.min(j.job.paths.len().saturating_sub(1));
    }

    /// Shift that brings the whole job (leads and kerf included) inside the
    /// soft limits, if it fits there at all.
    pub fn inside_shift(&self) -> Option<Point> {
        let j = self.job.as_ref()?;
        let [ox, oy, _] = self.work_offset;
        let pts = j.ops.iter().filter_map(|op| match *op {
            Op::Rapid(p) | Op::Cut { to: p, .. } => Some(Point::new(p.x + ox, p.y + oy)),
            _ => None,
        });
        let (lo, hi) = bounds(pts)?;
        let axis = |lo: f64, hi: f64, min: f64, max: f64| -> Option<f64> {
            if hi - lo > max - min {
                None
            } else if lo < min {
                Some(min - lo + 0.5)
            } else if hi > max {
                Some(max - hi - 0.5)
            } else {
                Some(0.0)
            }
        };
        let d = Point::new(axis(lo.x, hi.x, self.cfg.x.soft_min, self.cfg.x.soft_max)?, axis(lo.y, hi.y, self.cfg.y.soft_min, self.cfg.y.soft_max)?);
        Some(d)
    }

    /// Move every part by `d` [mm].
    pub fn shift_all(&mut self, d: Point) {
        self.snapshot();
        for p in &mut self.parts {
            p.place.x += d.x;
            p.place.y += d.y;
        }
        self.rebuild_job();
    }

    /// Does any toolpath point fall outside the soft limits once placed at W0?
    pub fn job_outside_bed(&self) -> bool {
        let Some(j) = &self.job else { return false };
        let [ox, oy, _] = self.work_offset;
        let (x, y) = (&self.cfg.x, &self.cfg.y);
        let m = self.cfg.safety_margin.max(0.0);
        j.ops.iter().any(|op| match *op {
            Op::Rapid(p) | Op::Cut { to: p, .. } => {
                let (px, py) = (p.x + ox, p.y + oy);
                px < x.soft_min + m - 1e-6 || px > x.soft_max - m + 1e-6 || py < y.soft_min + m - 1e-6 || py > y.soft_max - m + 1e-6
            }
            _ => false,
        })
    }

    /// Where head `t`'s tip can go: the soft limits moved by its offset
    /// (machine XY, min and max corners).
    pub fn head_area(&self, t: Tool) -> (Point, Point) {
        let o = self.offset_of(t);
        let (x, y) = (&self.cfg.x, &self.cfg.y);
        let m = self.cfg.safety_margin.max(0.0);
        (Point::new(x.soft_min + o[0] + m, y.soft_min + o[1] + m), Point::new(x.soft_max + o[0] - m, y.soft_max + o[1] - m))
    }

    /// Heads a job can use: the torch, and the scriber / marker when on.
    pub fn work_heads(&self) -> Vec<Tool> {
        [Tool::Torch, Tool::Scribe, Tool::Marker].into_iter().filter(|&t| self.tool_enabled(t)).collect()
    }

    /// The area every head in use can reach (none if they don't overlap).
    pub fn safe_area(&self) -> Option<(Point, Point)> {
        let mut lo = Point::new(f64::MIN, f64::MIN);
        let mut hi = Point::new(f64::MAX, f64::MAX);
        for t in self.work_heads() {
            let (a, b) = self.head_area(t);
            lo = Point::new(lo.x.max(a.x), lo.y.max(a.y));
            hi = Point::new(hi.x.min(b.x), hi.y.min(b.y));
        }
        (lo.x < hi.x && lo.y < hi.y).then_some((lo, hi))
    }

    /// Paths (1-based) with a point outside what their head can reach, at
    /// the current work zero.
    pub fn paths_outside_head_area(&self) -> Vec<usize> {
        let Some(j) = &self.job else { return vec![] };
        let [ox, oy, _] = self.work_offset;
        let mut bad = vec![];
        for (i, p) in j.job.paths.iter().enumerate() {
            let head = match p.kind {
                PathKind::Mark => Tool::Scribe,
                PathKind::Pen => Tool::Marker,
                _ => Tool::Torch,
            };
            let (lo, hi) = self.head_area(head);
            let out = |q: &Point| {
                let (x, y) = (q.x + ox, q.y + oy);
                x < lo.x - 1e-6 || x > hi.x + 1e-6 || y < lo.y - 1e-6 || y > hi.y + 1e-6
            };
            let leads = j.cam.get(i).map(|c| c.lead_in.iter().chain(c.lead_out.iter()).any(out)).unwrap_or(false);
            if p.pts.iter().any(out) || leads {
                bad.push(i + 1);
            }
        }
        bad
    }

    /// Planned path nearest to `p` (job coordinates): (index into `cam`, distance).
    pub fn nearest_planned(&self, p: Point) -> Option<(usize, f64)> {
        let j = self.job.as_ref()?;
        j.cam
            .iter()
            .enumerate()
            .filter_map(|(i, pl)| cam::nearest_on(&pl.contour.pts, p).map(|n| (i, n.3)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Pierce at (the point of the contour nearest to) `p`, job coordinates.
    pub fn set_pierce_point(&mut self, p: Point) -> bool {
        let Some((i, _)) = self.nearest_planned(p) else { return false };
        let j = self.job.as_ref().unwrap();
        let (k, src) = (j.owner[i], j.cam[i].src);
        let part = &mut self.parts[k];
        let raw = part.to_raw(p);
        part.edits.entry(src).or_default().start = Some(raw);
        self.rebuild_job();
        true
    }

    /// Ignored path nearest to `p` (job coordinates): (index into `ignored`, distance).
    pub fn nearest_ignored(&self, p: Point) -> Option<(usize, f64)> {
        let j = self.job.as_ref()?;
        j.ignored
            .iter()
            .enumerate()
            .filter_map(|(i, (_, _, pl))| cam::nearest_on(&pl.pts, p).map(|n| (i, n.3)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Drawing path nearest to `p` (job coordinates), cut, ignored or on an
    /// Off layer: (part, raw path index, distance).
    pub fn nearest_raw(&self, p: Point) -> Option<(usize, usize, f64)> {
        let j = self.job.as_ref()?;
        let cut = j.cam.iter().enumerate().filter_map(|(i, pl)| cam::nearest_on(&pl.contour.pts, p).map(|n| (j.owner[i], pl.src, n.3)));
        let other = j.ignored.iter().chain(&j.off).filter_map(|(k, src, pl)| cam::nearest_on(&pl.pts, p).map(|n| (*k, *src, n.3)));
        cut.chain(other).min_by(|a, b| a.2.total_cmp(&b.2))
    }

    /// Put these drawing paths (part, raw index) on layer `name`.
    pub fn set_layer(&mut self, paths: &[(usize, usize)], name: &str) {
        let name = name.trim();
        if name.is_empty() || paths.is_empty() {
            return;
        }
        self.snapshot();
        for &(k, i) in paths {
            if let Some(p) = self.parts.get_mut(k).and_then(|p| p.raw.get_mut(i)) {
                p.layer = name.to_string();
            }
        }
        for part in &mut self.parts {
            let mut layers: Vec<String> = vec![];
            for p in &part.raw {
                if !layers.contains(&p.layer) {
                    layers.push(p.layer.clone());
                }
            }
            part.layers = layers;
        }
        self.rebuild_job();
        let n = paths.len();
        self.toast(format!("{n} path{} on layer {name}", if n == 1 { "" } else { "s" }));
    }

    /// Cut an ignored path again.
    pub fn enable_ignored(&mut self, i: usize) {
        let Some(&(k, src, _)) = self.job.as_ref().and_then(|j| j.ignored.get(i)) else { return };
        self.snapshot();
        if let Some(e) = self.parts.get_mut(k).and_then(|p| p.edits.get_mut(&src)) {
            e.skip = false;
            if *e == PathEdit::default() {
                self.parts[k].edits.remove(&src);
            }
        }
        self.rebuild_job();
    }

    pub fn edit_nearest(&mut self, p: Point, f: impl FnOnce(&mut PathEdit)) {
        let Some((i, _)) = self.nearest_planned(p) else { return };
        let j = self.job.as_ref().unwrap();
        let (k, src) = (j.owner[i], j.cam[i].src);
        let edits = &mut self.parts[k].edits;
        let e = edits.entry(src).or_default();
        f(e);
        if *e == PathEdit::default() {
            edits.remove(&src);
        }
        self.rebuild_job();
    }

    /// Part whose outline box contains `p` (work coordinates), topmost
    /// (last drawn) first.
    pub fn part_at(&self, p: Point) -> Option<usize> {
        let pad = 2.0;
        let under: Vec<usize> = (0..self.parts.len())
            .rev()
            .filter(|&i| {
                let (lo, hi) = self.parts[i].bbox;
                p.x >= lo.x - pad && p.x <= hi.x + pad && p.y >= lo.y - pad && p.y <= hi.y + pad
            })
            .collect();
        if under.len() < 2 {
            return under.first().copied();
        }
        // Parts over each other (one sitting in another's hole): the one with
        // a line nearest the mouse.
        let Some(j) = self.job.as_ref() else { return under.first().copied() };
        let mut best: Option<(f64, usize)> = None;
        for (i, pl) in j.cam.iter().enumerate() {
            let k = j.owner.get(i).copied().unwrap_or(usize::MAX);
            if !under.contains(&k) {
                continue;
            }
            if let Some(n) = cam::nearest_on(&pl.contour.pts, p) {
                if best.is_none_or(|b| n.3 < b.0) {
                    best = Some((n.3, k));
                }
            }
        }
        best.map(|b| b.1).or(under.first().copied())
    }

    /// Dragging part `k` by `off`: if one of its 3×3 box points (corners,
    /// edge centres, centre) comes within `radius` mm of where the torch or
    /// the laser points, pull it exactly there. Returns the offset to use and
    /// the head point it snapped to (work coordinates).
    pub fn drag_snap(&self, k: usize, off: Point, radius: f64) -> (Point, Option<(Point, Tool)>) {
        let Some(part) = self.parts.get(k) else { return (off, None) };
        if radius <= 0.0 {
            return (off, None);
        }
        let (lo, hi) = part.bbox;
        let heads = self.snap_heads();
        let mut best: Option<(f64, Point, Point, Tool)> = None;
        for t in heads {
            let o = self.offset_of(t);
            let h = Point::new(self.st.pos[0] + o[0] - self.work_offset[0], self.st.pos[1] + o[1] - self.work_offset[1]);
            for fx in [0.0, 0.5, 1.0] {
                for fy in [0.0, 0.5, 1.0] {
                    let p = Point::new(lo.x + (hi.x - lo.x) * fx + off.x, lo.y + (hi.y - lo.y) * fy + off.y);
                    let d = p.dist(h);
                    if d < radius && best.is_none_or(|b| d < b.0) {
                        best = Some((d, p, h, t));
                    }
                }
            }
        }
        match best {
            Some((_, p, h, t)) => (Point::new(off.x + h.x - p.x, off.y + h.y - p.y), Some((h, t))),
            None => (off, None),
        }
    }

    /// Where the snap head (torch or laser) points now, work coordinates.
    pub fn snap_point(&self) -> Point {
        let o = self.offset_of(self.snap_head);
        Point::new(self.st.pos[0] + o[0] - self.work_offset[0], self.st.pos[1] + o[1] - self.work_offset[1])
    }

    /// Put point  of part k (a corner, an edge centre, the centre or the
    /// drawing's own 0,0) where the snap head points now.
    /// The other selected parts keep their place relative to part k.
    /// Rotate (degrees, counter-clockwise) and/or mirror part `k` about the
    /// centre of its box, which stays where it is.
    pub fn turn_part(&mut self, k: usize, deg: f64, mirror: bool) {
        let Some(part) = self.parts.get(k) else { return };
        let centre = |b: (Point, Point)| Point::new((b.0.x + b.1.x) / 2.0, (b.0.y + b.1.y) / 2.0);
        let before = centre(part.bbox);
        self.snapshot();
        let part = &mut self.parts[k];
        part.rotate = (part.rotate + deg).rem_euclid(360.0);
        if mirror {
            part.mirror = !part.mirror;
        }
        self.rebuild_job();
        let after = centre(self.parts[k].bbox);
        let part = &mut self.parts[k];
        part.place.x += before.x - after.x;
        part.place.y += before.y - after.y;
        self.rebuild_job();
    }

    pub fn snap_part(&mut self, k: usize, a: Anchor) {
        let at = self.snap_point();
        let Some(part) = self.parts.get(k) else { return };
        // Where that box point of part k is now → how far the group moves.
        let d = match a {
            Anchor::Grid(c, r) => {
                let (lo, hi) = part.bbox;
                let p = Point::new(lo.x + (hi.x - lo.x) * c as f64 / 2.0, lo.y + (hi.y - lo.y) * r as f64 / 2.0);
                Point::new(at.x - p.x, at.y - p.y)
            }
            Anchor::AsDrawn => Point::default(),
        };
        let others: Vec<usize> = if self.is_sel(k) { self.selection().into_iter().filter(|&o| o != k).collect() } else { vec![] };
        self.snapshot();
        for o in others {
            let q = &mut self.parts[o];
            q.place.x += d.x;
            q.place.y += d.y;
        }
        let part = &mut self.parts[k];
        part.anchor = a;
        part.place = at;
        if !self.is_sel(k) {
            self.select_only(k);
        }
        self.sel = k;
        self.picked.remove(&k);
        self.rebuild_job();
        self.view.needs_fit = true;
    }

    pub fn remove_part(&mut self, k: usize) {
        if k < self.parts.len() {
            self.snapshot();
            self.picked.clear();
            self.parts.remove(k);
            if self.sel > k || self.sel >= self.parts.len() {
                self.sel = self.sel.saturating_sub(1);
            }
            self.start_path = 0;
            self.rebuild_job();
        }
    }

    /// Move part `k` one place earlier (-1) or later (+1) in the cut order.
    pub fn reorder_part(&mut self, k: usize, up: bool) {
        let to = if up { k.checked_sub(1) } else { Some(k + 1).filter(|&t| t < self.parts.len()) };
        if let Some(t) = to {
            self.snapshot();
            self.picked.clear();
            self.parts.swap(k, t);
            if self.sel == k {
                self.sel = t;
            } else if self.sel == t {
                self.sel = k;
            }
            self.start_path = 0;
            self.rebuild_job();
        }
    }

    /// Ops translated from work to machine coordinates.
    fn machine_ops(&self) -> Vec<Op> {
        let Some(j) = &self.job else { return vec![] };
        self.to_machine(&j.ops)
    }

    fn to_machine(&self, ops: &[Op]) -> Vec<Op> {
        let [ox, oy, oz] = self.work_offset;
        ops
            .iter()
            .map(|op| match *op {
                Op::Rapid(p) => Op::Rapid(Point::new(p.x + ox, p.y + oy)),
                Op::RapidAbs(p) => Op::Rapid(p),
                Op::Cut { to, feed, thc } => Op::Cut { to: Point::new(to.x + ox, to.y + oy), feed, thc },
                Op::Z { height, feed } => Op::Z { height: height + oz, feed },
                Op::ZAtLeast { height, feed } => Op::ZAtLeast { height: height + oz, feed },
                // ZTop and Park stay machine positions (a probe's plate shift
                // must not move them past the top of Z). The simulator's
                // probe stops on its plate (work Z 0 of the job).
                ref o => o.clone(),
            })
            .collect()
    }

    /// Paths the "Paths" range keeps (None = all of them).
    pub fn path_keep(&self) -> Option<Vec<bool>> {
        let n = self.job.as_ref()?.job.paths.len();
        if self.path_range.trim().is_empty() {
            return None;
        }
        mp_core::toolpath::parse_path_range(&self.path_range, n).ok()
    }

    /// Path `i` is cut by the next start (in the range, not before the start path).
    pub fn path_will_cut(&self, i: usize) -> bool {
        i >= self.start_path && self.path_keep().is_none_or(|k| k.get(i).copied().unwrap_or(false))
    }

    /// (first op, end op) of each of `n` paths in `ops` (None: not in them).
    fn spans_of(ops: &[Op], n: usize) -> Vec<Option<(usize, usize)>> {
        let mut out = vec![None; n];
        let starts: Vec<(usize, usize)> = ops.iter().enumerate().filter_map(|(k, o)| if let Op::PathStart { index } = o { Some((*index, k)) } else { None }).collect();
        for (w, &(index, k)) in starts.iter().enumerate() {
            let end = starts.get(w + 1).map_or(ops.len(), |s| s.1);
            if let Some(s) = out.get_mut(index) {
                *s = Some((k, end));
            }
        }
        out
    }

    /// Cut path `i` (0-based) on its own, e.g. once more after a bad cut;
    /// the rest of the job is left alone.
    pub fn cut_only(&mut self, i: usize) {
        if let Some(e) = self.hmap_blocks() {
            self.toast(e);
            return;
        }
        let Some(j) = &self.job else { return };
        let mut keep = vec![false; j.job.paths.len()];
        let Some(k) = keep.get_mut(i) else { return };
        *k = true;
        let ops = j.job.to_ops_only(&self.cfg, &self.params, Some(&keep));
        let spans = Self::spans_of(&ops, keep.len());
        let ops = self.to_machine(&ops);
        let label = format!("Job {} – path {} only", j.name, i + 1);
        self.run_spans = Some(spans);
        self.run_is_job = true;
        self.run_total = ops.len();
        self.machine.send(Cmd::ThcTarget(self.cfg.thc.target_volts));
        self.thc_hist.clear();
        self.machine.send(Cmd::Run { ops, start_at: 0, work_z: self.work_offset[2], label });
    }

    pub(super) fn start_job(&mut self) {
        self.flash("start");
        // Paths a head cannot reach: ask first ("Start anyway" comes back
        // here with the check done).
        if self.job.is_some() && !std::mem::take(&mut self.area_checked) {
            let bad = self.paths_outside_head_area();
            if !bad.is_empty() {
                self.area_ask = Some(bad);
                return;
            }
        }
        if self.job.is_none() {
            self.toast("Open a file first");
            return;
        }
        if let Some(e) = self.hmap_blocks() {
            self.toast(e);
            return;
        }
        let Some(j) = &self.job else { return };
        if !self.path_range.trim().is_empty() {
            match mp_core::toolpath::parse_path_range(&self.path_range, j.job.paths.len()) {
                Err(e) => {
                    self.toast(format!("Paths to cut: {e}"));
                    return;
                }
                Ok(keep) => {
                    // Only those paths (and from the start path on).
                    let keep: Vec<bool> = keep.iter().enumerate().map(|(i, &k)| k && i >= self.start_path).collect();
                    if !keep.contains(&true) {
                        self.toast("No path to cut: check the Paths range and the start path");
                        return;
                    }
                    let n = keep.iter().filter(|&&k| k).count();
                    let raw = j.job.to_ops_only(&self.cfg, &self.params, Some(&keep));
                    let spans = Self::spans_of(&raw, keep.len());
                    let ops = self.to_machine(&raw);
                    let label = format!("Job {} ({n} of {} paths)", j.name, keep.len());
                    self.run_spans = Some(spans);
                    self.run_is_job = true;
                    self.run_total = ops.len();
                    self.machine.send(Cmd::ThcTarget(self.cfg.thc.target_volts));
                    self.thc_hist.clear();
                    self.machine.send(Cmd::Run { ops, start_at: 0, work_z: self.work_offset[2], label });
                    return;
                }
            }
        }
        let start_at = j.path_op_start.get(self.start_path).copied().unwrap_or(0);
        let ops = self.machine_ops();
        let label = format!("Job {}", j.name);
        self.run_spans = None;
        self.run_is_job = true;
        self.run_total = ops.len();
        self.machine.send(Cmd::ThcTarget(self.cfg.thc.target_volts));
        self.thc_hist.clear();
        self.machine.send(Cmd::Run { ops, start_at, work_z: self.work_offset[2], label });
    }

    /// Run macro i (Settings → Macros) from where the head is now.
    pub fn run_macro(&mut self, i: usize) {
        self.flash(format!("macro{i}"));
        let Some(m) = self.cfg.macros.get(i).cloned() else {
            self.toast(format!("There is no macro {}", i + 1));
            return;
        };
        self.run_steps(&m.name, &m.steps);
    }

    /// Run macro steps from where the head is now. Home steps split it: each
    /// part runs once the one before has finished.
    pub fn run_steps(&mut self, name: &str, steps: &[mp_core::config::MacroStep]) {
        use mp_core::config::MacroStep;
        if steps.iter().any(|s| matches!(s, MacroStep::Home(_))) {
            let mut parts = std::collections::VecDeque::new();
            let mut cur = vec![];
            for s in steps {
                if let MacroStep::Home(h) = s {
                    if !cur.is_empty() {
                        parts.push_back(MacroPart::Steps(std::mem::take(&mut cur)));
                    }
                    parts.push_back(MacroPart::Home(h.axes()));
                } else {
                    cur.push(*s);
                }
            }
            if !cur.is_empty() {
                parts.push_back(MacroPart::Steps(cur));
            }
            self.macro_parts = Some(MacroRun { name: name.to_string(), parts, waiting: None });
            self.macro_tick();
            return;
        }
        self.run_part(name, steps);
    }

    /// Next part of a macro with Home steps, once the last part is done.
    fn macro_tick(&mut self) {
        let Some(mut r) = self.macro_parts.take() else { return };
        if let Some((sent, seen_busy, home_seq, stop_seq, notice_seq)) = r.waiting {
            let busy = self.busy() || self.st.run != RunState::Idle;
            if self.st.stop_seq != stop_seq || self.st.estop || self.st.notice_seq != notice_seq {
                return; // stopped or failed: the rest doesn't run
            }
            if busy {
                r.waiting = Some((sent, true, home_seq, stop_seq, notice_seq));
                self.macro_parts = Some(r);
                return;
            }
            let homed = home_seq.is_none_or(|h| self.st.home_seq != h);
            if !seen_busy && !homed {
                if sent.elapsed() > std::time::Duration::from_secs(3) {
                    self.toast(format!("Macro \"{}\" stopped: the step didn't start", r.name));
                    return;
                }
                self.macro_parts = Some(r);
                return;
            }
            if home_seq.is_some() && !homed {
                return; // homing didn't finish
            }
            r.waiting = None;
        }
        let Some(p) = r.parts.pop_front() else { return };
        let home_seq = match &p {
            MacroPart::Home(axes) => {
                self.home(axes);
                Some(self.st.home_seq)
            }
            MacroPart::Steps(s) => {
                let s = s.clone();
                self.run_part(&r.name, &s);
                None
            }
        };
        r.waiting = Some((std::time::Instant::now(), false, home_seq, self.st.stop_seq, self.st.notice_seq));
        self.macro_parts = Some(r);
    }

    fn run_part(&mut self, name: &str, steps: &[mp_core::config::MacroStep]) {
        let [ox, oy, oz] = self.work_offset;
        let at = Point::new(self.st.pos[0] - ox, self.st.pos[1] - oy);
        let mut ops = vec![];
        mp_core::toolpath::macro_ops(steps, &self.cfg, self.st.pos[2] - oz, at, &mut ops);
        if ops.is_empty() {
            self.toast(format!("Macro \"{name}\" has no steps"));
            return;
        }
        let ops = self.to_machine(&ops);
        self.run_is_job = false;
        self.machine.send(Cmd::Run { ops, start_at: 0, work_z: oz, label: format!("Macro \"{name}\"") });
    }

    /// What F-key `n` (0 = F1) does: its button text and description, or
    /// `None` when it is off.
    pub fn fkey_label(&self, n: usize) -> Option<(String, String)> {
        use mp_core::config::FKeyMode;
        let k = self.cfg.fkeys.get(n)?;
        let fmt = |v: Option<f64>, none: &str| v.map_or(none.to_string(), |v| format!("{v:.0}"));
        match k.mode {
            FKeyMode::Off => None,
            FKeyMode::Park => {
                let name = if k.label.trim().is_empty() { "Park".to_string() } else { k.label.clone() };
                let mut p = k.pos;
                p.x = p.x.map(|v| self.mach_shown(0, v));
                p.y = p.y.map(|v| self.mach_shown(1, v));
                Some((name, format!("Park: Z {} first, then X {} Y {} (machine)", fmt(p.z, "top"), fmt(p.x, "–"), fmt(p.y, "–"))))
            }
            FKeyMode::Macro => {
                let m = self.cfg.macros.get(k.macro_idx);
                let name = if !k.label.trim().is_empty() {
                    k.label.clone()
                } else {
                    m.map_or("(no macro)".to_string(), |m| m.name.clone())
                };
                Some((name, format!("Macro: {}", m.map_or("deleted – pick one in Settings → F-keys", |m| m.name.as_str()))))
            }
        }
    }

    /// Carry out F-key `n` (0 = F1): park or run its macro.
    pub fn run_fkey(&mut self, n: usize) {
        self.flash(format!("fkey{n}"));
        use mp_core::config::FKeyMode;
        let Some(k) = self.cfg.fkeys.get(n).cloned() else { return };
        if self.busy() {
            return;
        }
        match k.mode {
            FKeyMode::Off => {}
            FKeyMode::Park => {
                let p = k.pos;
                let ops = vec![Op::Park { x: p.x, y: p.y, z: p.z }];
                self.run_is_job = false;
                self.machine.send(Cmd::Run { ops, start_at: 0, work_z: self.work_offset[2], label: format!("F{} park", n + 1) });
            }
            FKeyMode::Macro => self.run_macro(k.macro_idx),
        }
    }

    /// Find the material top under the torch now (ohmic / floating head),
    /// make it Material Z and work Z 0, then go to travel height.
    pub fn probe_material(&mut self) {
        let travel = self.params.floating_height;
        self.probe_then_lift(travel, "Probe material");
    }

    /// Probe test: probe, then lift the test amount above the plate, to
    /// measure the gap and check the correction.
    pub fn probe_test(&mut self, lift: f64) {
        if self.st.run != RunState::Idle {
            self.toast("Machine busy");
            return;
        }
        self.probe_then_lift(lift, "Probe test");
        self.toast(format!("Probe test: measure the gap, it should be {} {}", self.fmt_len(lift), self.unit()));
    }

    fn probe_then_lift(&mut self, lift: f64, label: &str) {
        let s = &self.cfg.sensing;
        if !s.ohmic && !s.floating_switch && !self.offline() {
            self.toast("Turn on ohmic or floating-head sensing first (Settings → Functions)");
            return;
        }
        // The search starts here and goes down slowly (detection height +
        // 25 mm at most). The simulator's plate is at work Z 0.
        let work_z = if self.offline() { self.work_offset[2] } else { self.st.pos[2] - s.detection_height };
        let ops = vec![Op::ProbeMaterial, Op::Z { height: work_z + lift, feed: self.cfg.z.jog_speed }];
        self.probe_manual = Some(false);
        self.run_is_job = false;
        self.machine.send(Cmd::Run { ops, start_at: 0, work_z, label: label.into() });
    }

    /// Home these axes (empty = all, in the order from the settings).
    pub fn home(&mut self, axes: &[mp_core::config::Axis]) {
        // On the real machine homing needs switches: ask instead of silently
        // doing nothing.
        if !self.offline() && !self.cfg.home_switches {
            self.ask_switches = Some(axes.to_vec());
            return;
        }
        self.machine.send(Cmd::Home(axes.to_vec()));
    }

    /// Offset [mm] of a tool point from the torch.
    pub fn offset_of(&self, t: Tool) -> [f64; 2] {
        match t {
            Tool::Torch => [0.0, 0.0],
            Tool::Laser => self.cfg.functions.laser_offset,
            Tool::Scribe => self.cfg.functions.scriber_offset,
            Tool::Marker => self.cfg.functions.marker_offset,
            Tool::Camera if self.cfg.camera.enabled => self.cfg.camera.offset,
            Tool::Camera => [0.0, 0.0],
        }
    }

    /// The head is fitted (scriber / marker switched on, camera on).
    pub fn tool_enabled(&self, t: Tool) -> bool {
        match t {
            Tool::Scribe => self.cfg.functions.scriber_enabled,
            Tool::Marker => self.cfg.functions.marker_enabled,
            Tool::Camera => self.cfg.camera.enabled,
            _ => true,
        }
    }

    /// Heads a part can snap to / trace round: the torch, and the laser and
    /// camera once their offsets are set.
    pub fn snap_heads(&self) -> Vec<Tool> {
        [Tool::Torch, Tool::Laser, Tool::Camera].into_iter().filter(|&t| t == Tool::Torch || self.offset_of(t) != [0.0, 0.0]).collect()
    }

    /// Choose the snap head and remember it (machine.toml).
    pub fn set_snap_head(&mut self, t: Tool) {
        self.snap_head = t;
        if self.cfg.ui.snap_head != t.label() {
            self.cfg.ui.snap_head = t.label().into();
            self.save_cfg();
        }
    }

    /// Choose the position readout's head point and remember it.
    pub fn set_head_point(&mut self, t: Tool) {
        self.tool = t;
        if self.cfg.ui.head_point != t.label() {
            self.cfg.ui.head_point = t.label().into();
            self.save_cfg();
        }
    }

    /// Head that "Trace outline" goes round (remembered; torch if the
    /// remembered one has no offset any more).
    pub fn trace_head(&self) -> Tool {
        Tool::from_label(&self.cfg.ui.trace_head).filter(|t| self.snap_heads().contains(t)).unwrap_or(Tool::Torch)
    }

    /// The torch is on and there is an arc: what the flame on screen shows.
    /// With the Plasma Interface the arc voltage tells (under 15 V = no arc:
    /// not transferred yet, or gone out); otherwise the torch output.
    pub fn arc_lit(&self) -> bool {
        if !self.st.torch {
            return false;
        }
        match self.st.diag {
            Some(g) if self.cfg.thc.interface_enabled && g.rs485_ok() => crate::machine::arc_present(g.arc_raw),
            _ => true,
        }
    }

    pub fn tool_offset(&self) -> [f64; 2] {
        self.offset_of(self.tool)
    }

    /// Machine XY of the selected tool point.
    pub fn tool_pos(&self) -> [f64; 2] {
        let o = self.tool_offset();
        [self.st.pos[0] + o[0], self.st.pos[1] + o[1]]
    }

    /// Put W0 (X and Y) at the selected tool point.
    pub fn zero_xy_at_tool(&mut self) {
        let p = self.tool_pos();
        self.work_offset[0] = p[0];
        self.work_offset[1] = p[1];
        self.view.needs_fit = true;
    }

    /// Go to work X / Y / Z ( as typed in the display units, empty =
    /// stay) with the selected head point. Refused outside the soft limits,
    /// or on an axis that isn't homed (connected), whose position isn't known.
    pub fn go_to_work(&mut self, f: &[String; 3]) -> Result<(), String> {
        let k = if self.cfg.imperial_display { 25.4 } else { 1.0 };
        let toff = self.tool_offset();
        let names = ["X", "Y", "Z"];
        let mut t: [Option<f64>; 3] = [None; 3];
        for i in 0..3 {
            let s = f[i].trim().replace(',', ".");
            if s.is_empty() {
                continue;
            }
            let v: f64 = s.parse().map_err(|_| format!("{}: not a number", names[i]))?;
            let tool_mach = self.work_offset[i] + self.axis_sign(i) * v * k;
            t[i] = Some(if i < 2 { tool_mach - toff[i] } else { tool_mach });
        }
        if t.iter().all(|v| v.is_none()) {
            return Err("Type where to go".into());
        }
        if self.busy() {
            return Err("The machine is busy".into());
        }
        let axes = [&self.cfg.x, &self.cfg.y, &self.cfg.z];
        for i in 0..3 {
            let Some(v) = t[i] else { continue };
            if !self.offline() && !self.st.homed_axes[i] {
                return Err(format!("{} is not homed, so its position isn't known. Home it first.", names[i]));
            }
            let (lo, hi) = (axes[i].soft_min, axes[i].soft_max);
            if v < lo - 1e-6 || v > hi + 1e-6 {
                let (a, b) = if i < 2 { (self.mach_shown(i, lo), self.mach_shown(i, hi)) } else { (lo, hi) };
                return Err(format!(
                    "{} is outside the soft limits (machine {} to {} {})",
                    names[i],
                    self.fmt_len(a.min(b)),
                    self.fmt_len(a.max(b)),
                    self.unit()
                ));
            }
        }
        if t[0].is_some() || t[1].is_some() {
            // XY at the travel height, then down to Z if given.
            let p = Point::new(t[0].unwrap_or(self.st.pos[0]), t[1].unwrap_or(self.st.pos[1]));
            let oz = self.work_offset[2];
            let safe_z = (oz + self.params.floating_height).min(self.cfg.z.soft_max);
            let mut ops = vec![];
            if self.st.pos[2] < safe_z - 0.05 {
                ops.push(Op::Z { height: safe_z, feed: self.cfg.z.jog_speed });
            }
            ops.push(Op::Cut { to: p, feed: self.cfg.x.jog_speed, thc: false });
            if let Some(z) = t[2] {
                ops.push(Op::Z { height: z, feed: self.cfg.z.jog_speed });
            }
            self.run_is_job = false;
            self.machine.send(Cmd::Run { ops, start_at: 0, work_z: oz, label: "Go to".into() });
        } else {
            self.machine.send(Cmd::MoveTo { target: t, feed: self.cfg.z.jog_speed });
        }
        Ok(())
    }

    /// Move so the selected tool point is at machine XY `p`.
    pub fn move_tool_to(&mut self, p: Point) {
        self.move_head_to(self.tool, p);
    }

    /// Move so head point `t` (torch, laser, scribe) is at machine XY `p`.
    pub fn move_head_to(&mut self, t: Tool, p: Point) {
        let o = self.offset_of(t);
        let feed = self.cfg.x.jog_speed;
        // Up to the travel height first.
        let oz = self.work_offset[2];
        let safe_z = (oz + self.params.floating_height).min(self.cfg.z.soft_max);
        if self.st.pos[2] < safe_z - 0.05 {
            let ops = vec![Op::Z { height: safe_z, feed: self.cfg.z.jog_speed }, Op::Cut { to: Point::new(p.x - o[0], p.y - o[1]), feed, thc: false }];
            self.run_is_job = false;
            self.machine.send(Cmd::Run { ops, start_at: 0, work_z: oz, label: format!("Move {} here", t.label().to_lowercase()) });
            return;
        }
        self.machine.send(Cmd::MoveTo { target: [Some(p.x - o[0]), Some(p.y - o[1]), None], feed });
    }

    /// Run head `t` (torch, laser or camera) once around the job's outline
    /// (torch off), at travel height and jog speed, to check where it lands
    /// on the sheet.
    pub fn trace_outline(&mut self, t: Tool) {
        let Some(j) = &self.job else { return };
        let Some((lo, hi)) = bounds(j.job.paths.iter().flat_map(|p| p.pts.iter().copied())) else { return };
        if self.cfg.ui.trace_head != t.label() {
            self.cfg.ui.trace_head = t.label().into();
            self.save_cfg();
        }
        let o = self.offset_of(t);
        let [ox, oy, oz] = self.work_offset;
        let m = |x: f64, y: f64| Point::new(x + ox - o[0], y + oy - o[1]);
        let feed = self.cfg.x.jog_speed;
        let mut ops = vec![];
        let safe_z = oz + self.params.floating_height;
        if self.st.pos[2] < safe_z {
            ops.push(Op::Z { height: safe_z, feed: self.cfg.z.jog_speed });
        }
        ops.push(Op::Cut { to: m(lo.x, lo.y), feed, thc: false });
        for (x, y) in [(hi.x, lo.y), (hi.x, hi.y), (lo.x, hi.y), (lo.x, lo.y)] {
            ops.push(Op::Cut { to: m(x, y), feed, thc: false });
        }
        self.run_is_job = false;
        self.machine.send(Cmd::Run { ops, start_at: 0, work_z: oz, label: "Trace outline".into() });
    }

    /// Dry run: head `t` follows every path the job would cut (cut order,
    /// cut speeds, the start path and Paths range), torch off, at travel
    /// height.
    pub fn trace_paths(&mut self, t: Tool) {
        let Some(j) = &self.job else { return };
        let n = j.job.paths.len();
        let keep: Vec<bool> = match self.path_keep() {
            Some(k) => k.iter().enumerate().map(|(i, &k)| k && i >= self.start_path).collect(),
            None => (0..n).map(|i| i >= self.start_path).collect(),
        };
        if !keep.contains(&true) {
            self.toast("No path to trace: check the Paths range and the start path");
            return;
        }
        let raw = j.job.to_ops_only(&self.cfg, &self.params, Some(&keep));
        if self.cfg.ui.trace_head != t.label() {
            self.cfg.ui.trace_head = t.label().into();
            self.save_cfg();
        }
        let o = self.offset_of(t);
        let oz = self.work_offset[2];
        let sh = |p: Point| Point::new(p.x - o[0], p.y - o[1]);
        let mut ops = vec![Op::ZAtLeast { height: oz + self.params.floating_height, feed: self.cfg.z.jog_speed }];
        for op in self.to_machine(&raw) {
            match op {
                Op::Rapid(p) => ops.push(Op::Rapid(sh(p))),
                Op::Cut { to, feed, .. } => ops.push(Op::Cut { to: sh(to), feed, thc: false }),
                Op::PathStart { index } => ops.push(Op::PathStart { index }),
                _ => {}
            }
        }
        self.run_is_job = false;
        self.machine.send(Cmd::Run { ops, start_at: 0, work_z: oz, label: "Trace paths".into() });
    }

    /// Save the machine settings changed outside the Settings window, and
    /// hand them to the machine thread.
    pub fn save_cfg(&mut self) {
        if let Err(e) = self.cfg.save(&self.cfg_path) {
            self.toast(format!("Could not save config: {e}"));
        }
        self.machine.send(Cmd::SetConfig(Box::new(self.cfg.clone())));
    }

    pub fn jog_feed(&self, z: bool) -> f64 {
        let base = if z { self.cfg.z.jog_speed } else { self.cfg.x.jog_speed };
        base * self.jog_pct as f64 / 100.0
    }

    /// Start/stop a continuous jog, or do one step move.
    /// Show button `id` pressed for a moment.
    pub fn flash(&mut self, id: impl Into<String>) {
        let id = id.into();
        self.flashes.retain(|(f, t)| *f != id && t.elapsed().as_millis() < 400);
        self.flashes.push((id, std::time::Instant::now()));
    }

    /// Button `id` was pressed in the last moment.
    pub fn flashing(&self, id: &str) -> bool {
        self.flashes.iter().any(|(f, t)| f == id && t.elapsed().as_millis() < 300)
    }

    /// A job is cutting (not paused): Z jogs become nudges.
    pub fn job_running(&self) -> bool {
        self.run_is_job && self.st.run == RunState::Running
    }

    pub fn jog(&mut self, dir: [i8; 3], pressed: bool) {
        // While a job runs: Z jog = nudge the torch for the rest of the job.
        if self.job_running() && dir[0] == 0 && dir[1] == 0 && dir[2] != 0 {
            if pressed {
                if self.cfg.run_z_step > 0.0 {
                    self.flash(format!("jog{dir:?}"));
                    self.machine.send(Cmd::ZNudge(dir[2] as f64 * self.cfg.run_z_step));
                }
                self.jog_held = Some(dir);
            } else {
                self.jog_held = None;
            }
            return;
        }
        if pressed {
            self.flash(format!("jog{dir:?}"));
        }        match self.jog_step {
            JogStep::Continuous => {
                if pressed && self.jog_held != Some(dir) {
                    let n = ((dir[0] as f64).powi(2) + (dir[1] as f64).powi(2) + (dir[2] as f64).powi(2)).sqrt().max(1.0);
                    let feed = self.jog_feed(dir[2] != 0 && dir[0] == 0 && dir[1] == 0);
                    self.machine.send(Cmd::JogStart {
                        dir: [dir[0] as f64 / n, dir[1] as f64 / n, dir[2] as f64 / n],
                        feed,
                    });
                    self.jog_held = Some(dir);
                } else if !pressed && self.jog_held == Some(dir) {
                    self.machine.send(Cmd::JogStop);
                    self.jog_held = None;
                }
            }
            JogStep::Step(s) => {
                if pressed {
                    let p = self.st.pos;
                    let target = [
                        (dir[0] != 0).then(|| p[0] + dir[0] as f64 * s),
                        (dir[1] != 0).then(|| p[1] + dir[1] as f64 * s),
                        (dir[2] != 0).then(|| p[2] + dir[2] as f64 * s),
                    ];
                    let feed = self.jog_feed(dir[2] != 0);
                    self.machine.send(Cmd::StepJog { target, feed });
                }
            }
        }
    }

    /// +1, or -1 for an X / Y axis whose home switch is at its max end when
    /// readouts count up from the home corner.
    pub fn axis_sign(&self, i: usize) -> f64 {
        if i < 2 && self.cfg.count_from_home && self.cfg.homing.corner.dirs()[i] > 0 { -1.0 } else { 1.0 }
    }

    /// Machine position `v` of axis `i` as shown: from the home corner.
    pub fn mach_shown(&self, i: usize, v: f64) -> f64 {
        if self.axis_sign(i) < 0.0 {
            let a = if i == 0 { &self.cfg.x } else { &self.cfg.y };
            a.soft_max - v
        } else {
            v
        }
    }

    pub fn fmt_len(&self, mm: f64) -> String {
        if self.cfg.imperial_display {
            format!("{:.4}", mm / 25.4)
        } else {
            format!("{:.2}", mm)
        }
    }

    pub fn unit(&self) -> &'static str {
        if self.cfg.imperial_display { "in" } else { "mm" }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        // Pressed buttons go back to normal on their own.
        if self.flashes.iter().any(|(_, t)| t.elapsed().as_millis() < 300) {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in &dropped {
            self.load_file(p);
        }
        // A key jog must never outlive the key: a text box or menu taking the
        // keyboard, or the window losing focus, can swallow the key release.
        use egui::Key;
        // A menu or list open: the arrow keys are for it, not for jogging.
        let menu = egui::Popup::is_any_open(ctx);
        let typing = ctx.egui_wants_keyboard_input() || self.settings.as_ref().is_some_and(|d| d.listening()) || menu;
        let unfocused = !ctx.input(|i| i.focused);
        if (typing || unfocused) && self.key_torch.is_some() {
            let n = self.key_torch.take().unwrap();
            self.machine.send(Cmd::Output { n, on: false });
        }
        if self.key_jog && (typing || unfocused) {
            if let Some(held) = self.jog_held {
                self.jog(held, false);
            }
            self.machine.send(Cmd::JogStop);
            self.jog_held = None;
            self.key_jog = false;
        }
        // Esc closes an open menu (and still stops anything that moves).
        if menu && ctx.input(|i| i.key_pressed(Key::Escape)) {
            egui::Popup::close_all(ctx);
            if self.busy() || self.st.run != RunState::Idle {
                self.machine.send(Cmd::Stop);
                self.flash("stop");
            }
            return;
        }
        if typing {
            return;
        }
        self.part_shortcuts(ctx);
        // Jog and torch keys (Settings → Controllers → Keyboard).
        use mp_core::config::KeyAction;
        // A key (or combination, e.g. Ctrl+8) counts only with exactly its
        // modifiers, so Ctrl+arrows still nudge parts.
        let combos: Vec<Vec<String>> = KeyAction::ALL.iter().map(|&a| self.cfg.keys.iter().filter(|b| b.action == a).map(|b| b.key.clone()).collect()).collect();
        let (esc, space, now) = ctx.input(|i| {
            let now: [bool; 7] = std::array::from_fn(|a| combos[a].iter().any(|c| settings::combo_down(i, c)));
            (i.key_pressed(Key::Escape), i.key_pressed(Key::Space) && !i.modifiers.any(), now)
        });
        let hit: [bool; 7] = std::array::from_fn(|a| now[a] && !self.keys_prev[a]);
        self.keys_prev = now;
        let k = |a: usize, b: usize| (now[a] as i8) - (now[b] as i8);
        let p = |a: usize, b: usize| (hit[a] as i8) - (hit[b] as i8);
        let (dir, pressed_dir, torch_key) = ([k(0, 1), k(2, 3), k(4, 5)], [p(0, 1), p(2, 3), p(4, 5)], now[6]);
        match (torch_key, self.key_torch) {
            (true, None) if !self.busy() && !self.st.estop => {
                let n = self.plasma_output();
                self.machine.send(Cmd::Output { n, on: true });
                self.key_torch = Some(n);
            }
            (false, Some(n)) => {
                self.machine.send(Cmd::Output { n, on: false });
                self.key_torch = None;
            }
            _ => {}
        }
        // Esc is STOP whenever anything moves; otherwise it first leaves pick mode.
        if esc && self.pick_pierce && !self.busy() {
            self.pick_pierce = false;
        } else if esc && !self.busy() && self.st.run == RunState::Idle && self.settings.as_ref().is_some_and(|d| !d.changed()) {
            // Idle: Esc closes Settings when nothing was changed in it.
            self.settings = None;
        } else if esc {
            self.machine.send(Cmd::Stop);
            self.flash("stop");
            self.jog_held = None;
        }
        if space {
            match self.st.run {
                RunState::Running | RunState::Homing => {
                    self.machine.send(Cmd::Pause);
                    self.flash("pause");
                }
                RunState::Paused => self.resume(),
                _ => {}
            }
        }
        // Z keys nudge the torch while a job runs (one press, one nudge).
        if self.job_running() && pressed_dir[0] == 0 && pressed_dir[1] == 0 && pressed_dir[2] != 0 {
            self.jog(pressed_dir, true);
            self.jog_held = None;
        }
        if self.busy() || self.st.estop {
            return;
        }
        // F1–F12: park keys / macros (Settings → F-keys).
        let fkeys = [
            Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12,
        ];
        if let Some(n) = ctx.input(|i| fkeys.iter().position(|&k| i.key_pressed(k))) {
            if self.fkey_label(n).is_some() {
                self.run_fkey(n);
                return;
            }
        }
        match self.jog_step {
            JogStep::Continuous => {
                let any = dir != [0, 0, 0];
                if any && self.jog_held != Some(dir) {
                    self.jog_held = None;
                    self.jog(dir, true);
                    self.key_jog = true;
                } else if !any && self.jog_held.is_some() && (self.key_jog || !ctx.input(|i| i.pointer.primary_down())) {
                    let held = self.jog_held.unwrap();
                    self.jog(held, false);
                    self.key_jog = false;
                }
            }
            JogStep::Step(_) => {
                if pressed_dir != [0, 0, 0] {
                    self.jog(pressed_dir, true);
                }
            }
        }
    }
}

/// Side panel body: scrolls vertically and never gets wider than the panel.
/// A row too wide to fit is clipped instead of widening the panel (egui grows
/// a side panel to fit its content, and the work area is then drawn over it).
fn fixed_column(ui: &mut egui::Ui, id: &str, body: impl FnOnce(&mut egui::Ui)) {
    // The column lives in a child Ui whose overflow the parent never sees:
    // the parent takes exactly the rect it had, so no row, however wide,
    // can make the side panel claim more of the window.
    let rect = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    child.shrink_clip_rect(rect);
    fixed_scroll(&mut child, id, body);
    ui.advance_cursor_after_rect(rect);
}

fn fixed_scroll(ui: &mut egui::Ui, id: &str, body: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width();
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
        let sb = ui.spacing().scroll;
        let w = if sb.floating { w } else { w - sb.bar_width - sb.bar_inner_margin };
        ui.set_max_width(w);
        ui.set_clip_rect(ui.clip_rect().intersect(egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(w, f32::INFINITY))));
        body(ui);
    });
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        // Keep the job on the sheet for next time.
        let ctx = egui::Context::default();
        self.remember_last_job(&ctx, true);
        // Never leave the machine running (or the torch on) behind us.
        self.machine.send(Cmd::Stop);
        std::thread::sleep(Duration::from_millis(300));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.st = self.machine.state();
        if self.st.home_seq != self.home_seq_seen {
            self.home_seq_seen = self.st.home_seq;
            if self.cfg.zero_xy_on_home {
                let p = self.tool_pos();
                let mut set = vec![];
                for i in 0..2 {
                    if self.st.home_done[i] {
                        self.work_offset[i] = p[i];
                        set.push(["X", "Y"][i]);
                    }
                }
                if !set.is_empty() {
                    self.view.needs_fit = true;
                    self.toast(format!("Work {} 0 set at home", set.join(" / ")));
                }
            }
        }
        if self.shots.is_some() && self.offline() {
            self.shots_tick(&ctx);
        }
        if self.macro_parts.is_some() {
            self.macro_tick();
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        // Arrow keys / Tab moved the focus along a long list (a drop-down or
        // a settings page): scroll it into view. Here, before anything is
        // drawn: a scroll asked for after its list was drawn is lost.
        let focus = ctx.memory(|m| m.focused());
        if focus != self.last_focus {
            let nav = ctx.input(|i| [egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::ArrowLeft, egui::Key::ArrowRight, egui::Key::Tab].iter().any(|&k| i.key_pressed(k)));
            if let (Some(r), true) = (focus.and_then(|id| ctx.read_response(id)), nav) {
                r.scroll_to_me(None);
            }
            self.last_focus = focus;
        }
        // Language changed (Settings saved): Chinese needs its font.
        let cjk = i18n::is_cjk();
        i18n::set(&self.cfg.language);
        if i18n::is_cjk() != cjk {
            theme::load_fonts(&ctx, i18n::is_cjk());
        }
        self.remember_last_job(&ctx, false);
        // Closing while the machine runs: ask first.
        if ctx.input(|i| i.viewport().close_requested()) && self.busy() && !self.close_ok {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_ask = true;
        }
        if self.close_ask {
            egui::Window::new("Close PlasmLogic?").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(&ctx, |ui| {
                ui.label("The machine is running.");
                ui.horizontal(|ui| {
                    if ui.button(egui::RichText::new("Stop and close").color(theme::DANGER())).clicked() {
                        self.machine.send(Cmd::Stop);
                        self.close_ok = true;
                        self.close_ask = false;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Keep running").clicked() {
                        self.close_ask = false;
                    }
                });
            });
        }
        // Development aid for screenshots: start the job once, in simulation only.
        if self.offline() && self.job.is_some() && std::env::var_os("PLASMLOGIC_AUTORUN").is_some() && !self.autorun_done {
            self.autorun_done = true;
            self.start_job();
        }
        // Start / macro requests from the controller's general inputs.
        if self.st.input_seq != self.input_seen {
            self.input_seen = self.st.input_seq;
            match self.st.input_action {
                mp_core::config::InputMode::Start => self.start_job(),
                mp_core::config::InputMode::Macro(i) => self.run_macro(i),
                _ => {}
            }
        }
        // A probe found the material: that is Material Z (and, from the
        // Probe button, work Z 0).
        self.hmap_tick();
        self.zero_bed_after_homing();
        if self.st.probe_seq != self.probe_seen {
            self.probe_seen = self.st.probe_seq;
            self.material_z = Some(self.st.probe_z);
            if self.probe_manual.take().is_some() {
                self.work_offset[2] = self.st.probe_z;
                self.toast(format!("Material found: work Z 0 set (machine Z {})", self.fmt_len(self.st.probe_z)));
            }
            self.plate_from_probe = true;
            self.last_work0 = self.work_offset[2];
        }
        // A Probe-button probe that ended without finding anything.
        match self.probe_manual {
            Some(false) if self.st.run != RunState::Idle => self.probe_manual = Some(true),
            Some(true) if self.st.run == RunState::Idle => self.probe_manual = None,
            _ => {}
        }
        // Warning screens asked for by input rules / macro steps.
        // THC target 0 V: the voltage the arc settled at goes into the box.
        if self.st.thc_learned.1 != self.thc_learned_seen {
            self.thc_learned_seen = self.st.thc_learned.1;
            if self.cfg.thc.target_volts <= 0.0 && self.st.thc_learned.0 > 0.0 {
                self.cfg.thc.target_volts = self.st.thc_learned.0;
                self.save_cfg();
                self.machine.send(Cmd::ThcTarget(self.cfg.thc.target_volts));
                self.toast(format!("THC target set from the arc: {:.0} V", self.cfg.thc.target_volts));
            }
        }
        if self.st.warn_seq != self.warn_seen {
            self.warn_seen = self.st.warn_seq;
            let i = self.st.warn_idx;
            if !self.warn_open.contains(&i) {
                self.warn_open.push(i);
            }
        }
        self.handle_input(&ctx);
        self.gamepad_tick(&ctx);
        self.jog_wheel_tick(&ctx);
        self.wheel_tick();
        self.record_thc();
        self.camera_tick(&ctx);

        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(theme::PANEL()).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(theme::BG()).inner_margin(egui::Margin::symmetric(12, 5)))
            .show(ui, |ui| self.status_bar(ui));
        if self.show_log {
            egui::Panel::bottom("log")
                .resizable(true)
                .default_size(160.0)
                .frame(egui::Frame::new().fill(theme::PANEL()).inner_margin(egui::Margin::same(8)))
                .show(ui, |ui| self.log_panel(ui));
        }
        egui::Panel::left("left")
            .exact_size(320.0)
            .frame(egui::Frame::new().fill(theme::PANEL()).inner_margin(egui::Margin::same(10)))
            .show(ui, |ui| {
                fixed_column(ui, "left-scroll", |ui| {
                    // Torch height right under the position, so the side
                    // view is on screen without scrolling.
                    self.dock_column(ui, 0);
                })
            });
        egui::Panel::right("right")
            .exact_size(340.0)
            .frame(egui::Frame::new().fill(theme::PANEL()).inner_margin(egui::Margin::same(10)))
            .show(ui, |ui| {
                fixed_column(ui, "right-scroll", |ui| {
                    self.dock_column(ui, 1);
                })
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG()))
            .show(ui, |ui| canvas::show(self, ui));

        canvas::layer_new_window(self, &ctx);
        self.card_edit_window(&ctx);
        self.nest_window(&ctx);
        self.calibrate_window(&ctx);
        self.debug_window(&ctx);
        self.goto_window(&ctx);
        self.setup_window(&ctx);
        self.hmap_window(&ctx);
        // Expander: the port picked in Settings connects at once (Cancel goes back).
        let e = self.settings.as_ref().map_or(&self.cfg.expander, |d| &d.cfg.expander);
        let want = (e.enabled, e.port.clone(), e.baud);
        if self.exp_port_sent.0.as_ref() != Some(&want) || (self.settings.is_some() && self.exp_port_sent.1.elapsed() > Duration::from_secs(1)) {
            self.machine.send(Cmd::ExpanderPort { enabled: want.0, port: want.1.clone(), baud: want.2 });
            self.exp_port_sent = (Some(want), Instant::now());
        }
        self.settings_window(&ctx);
        self.notice_window(&ctx);
        self.resume_window(&ctx);
        self.bed_size_window(&ctx);
        self.camera_window(&ctx);
        self.alerts(&ctx);

        if let Some((msg, t)) = &self.toast {
            if t.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            } else {
                let msg = msg.clone();
                egui::Area::new(egui::Id::unique("toast"))
                    .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -48.0])
                    .show(&ctx, |ui| {
                        egui::Frame::new()
                            .fill(theme::CARD_HI())
                            .stroke(egui::Stroke::new(1.0, theme::ACCENT()))
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(14, 8))
                            .show(ui, |ui| ui.add(egui::Label::new(msg).wrap_mode(egui::TextWrapMode::Extend)));
                    });
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }
}

#[cfg(test)]
mod part_tests {
    use super::*;

    fn part(rotate: f64, mirror: bool) -> Part {
        Part {
            name: String::new(),
            path: PathBuf::new(),
            raw: vec![],
            layers: vec![],
            edits: HashMap::new(),
            scale: 2.0,
            stretch: 1.0,
            rotate,
            mirror,
            anchor: Anchor::Grid(0, 0),
            place: Point::new(100.0, 50.0),
            shift: Point::new(3.0, 4.0),
            bbox: Default::default(),
            group: None,
        }
    }

    #[test]
    fn rotate_and_mirror_map_both_ways() {
        let q = Point::new(10.0, 1.0);
        // 90° counter-clockwise: +X goes to +Y.
        let r = part(90.0, false).shape(q);
        assert!((r.x + 2.0).abs() < 1e-9 && (r.y - 20.0).abs() < 1e-9, "{r:?}");
        // Mirror: X flips.
        let m = part(0.0, true).shape(q);
        assert!((m.x + 20.0).abs() < 1e-9 && (m.y - 2.0).abs() < 1e-9, "{m:?}");
        for (a, mi) in [(0.0, false), (37.0, false), (90.0, true), (271.5, true)] {
            let p = part(a, mi);
            let back = p.to_raw(p.to_work(q));
            assert!(back.dist(q) < 1e-9, "{a} {mi}: {back:?}");
        }
    }
}
#[cfg(test)]
mod import_tests {
    /// Run by hand: `cargo test -p mp-app myplasm_import -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn myplasm_import_on_this_pc() {
        println!("stores: {:?}", super::find_legacy_stores());
        let d = std::env::temp_dir().join(format!("pl-import-{}", std::process::id()));
        println!("{:?}", super::import_myplasm_materials(&d));
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            println!("{}:\n{}", e.file_name().to_string_lossy(), std::fs::read_to_string(e.path()).unwrap());
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}