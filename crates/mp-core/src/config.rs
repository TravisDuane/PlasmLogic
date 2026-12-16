//! Machine configuration and cutting parameters. Mirrors the MyPlasm
//! "Configuration" window (Electronics / Machine / Functions / Software) and
//! the main-window process parameters. Stored as TOML. Defaults are the
//! MyPlasm factory values. Every struct is `#[serde(default)]`, so config
//! files from older versions keep loading when fields are added.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("parse: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("serialize: {0}")]
    Ser(#[from] toml::ser::Error),
    #[error("{0}")]
    Format(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Axis {
    X,
    Y,
    Z,
    A,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AxisConfig {
    /// Travel per motor revolution [mm] ("X Axis move per motor rev").
    pub mm_per_rev: f64,
    /// Driver microstepping, in steps per motor revolution (e.g. 3200 = 1/16).
    pub steps_per_rev: u32,
    pub max_speed: f64,  // mm/min
    pub accel_ramp: f64, // MyPlasm "Acceleration ( RAMP )" units, kept verbatim
    /// Most acceleration / braking [mm/s²]. The firmware's own ramp is gentle
    /// at low speed but very steep near full speed; PlasmLogic holds it to this.
    pub accel: f64,
    pub jog_speed: f64,  // mm/min ("Hand speed")
    pub safe_speed: f64, // mm/min ("safety speed")
    pub backlash: f64,   // mm
    pub soft_min: f64,   // mm
    pub soft_max: f64,   // mm ("Axis soft limits")
    /// Driver direction reversed ("revers" next to microstepping).
    pub invert_dir: bool,
    pub homing_speed: f64, // mm/min
    pub homing_reverse: bool,
}

impl Default for AxisConfig {
    fn default() -> Self {
        Self {
            mm_per_rev: 38.1,
            steps_per_rev: 3200,
            max_speed: 10_160.0,
            accel_ramp: 20.0,
            accel: 500.0,
            jog_speed: 2_540.0,
            safe_speed: 762.0,
            backlash: 0.0,
            soft_min: 0.0,
            soft_max: 1_270.0,
            invert_dir: false,
            homing_speed: 1_016.0,
            homing_reverse: false,
        }
    }
}

impl AxisConfig {
    pub fn steps_per_mm(&self) -> f64 {
        self.steps_per_rev as f64 / self.mm_per_rev
    }
}

/// Microstepping choices offered by MyPlasm (steps per motor revolution).
pub const MICROSTEP_CHOICES: [u32; 10] = [200, 400, 800, 1600, 3200, 6400, 12800, 25600, 51200, 10000];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThcConfig {
    /// Plasma interface (arc voltage feedback over RS485) present.
    pub interface_enabled: bool,
    /// With the interface: fire the torch through its "Plasma start" relay
    /// (0xCF / 0xD0 over RS485) instead of OUT1.
    pub plasma_start_rs485: bool,
    pub wait_arc_ok: bool,
    /// Divider ratio of the plasma source's voltage output, arc volts per volt
    /// out (1 = 1:1, 50 = 50:1 as cutter manuals write it).
    pub voltage_divider: f64,
    /// Trim of the arc voltage against a meter (100 = as the interface reads).
    pub voltage_calibration_pct: f64,
    pub voltage_min: f64,
    pub voltage_max: f64,
    /// 0–100, MyPlasm "THC Speed".
    pub speed: u8,
    pub anti_dive_pct: f64,
    /// When the arc goes out mid-cut: back up along the cut and re-fire in
    /// the kerf instead of pausing (limits below).
    pub arc_auto_restart: bool,
    pub high_speed: bool,
    /// Auto restart: back up this far along the cut before re-firing, so the
    /// torch starts in the kerf already cut (no new pierce hole) [mm].
    pub restart_backup_mm: f64,
    /// Auto restart: wait this long with the torch off before re-firing
    /// (air settles, the torch cools a moment) [ms].
    pub restart_delay_ms: u32,
    /// Auto restart: pierce delay after re-firing. 0 = none (it starts in
    /// the open kerf) [ms].
    pub restart_pierce_ms: u32,
    /// Auto restart: most restarts on one contour, then the job pauses.
    pub restart_max_per_path: u32,
    /// Auto restart: most restarts in one job, then the job pauses.
    pub restart_max_per_job: u32,
    /// Count restarts per job as well (off: only per contour).
    pub restart_limit_job: bool,
    /// Auto restart: arc lost with less than this left of the contour (the
    /// lead-out, the last corner): no restart, go on to the next contour [mm].
    pub restart_skip_end_mm: f64,
    /// The arc does not start at all (no ARC OK within 3 s): fire again this
    /// many times before pausing. The pilot never transferred, so no hole.
    pub start_retries: u32,
    /// Height control on during cuts (needs the Plasma Interface).
    pub enabled: bool,
    /// Arc voltage to hold [V]; 0 = take it from the arc once it settles.
    pub target_volts: f64,
    /// Who moves Z for height control: PlasmLogic (software) or the controller.
    pub mode: ThcMode,
    /// Controller THC: pause the job if Z goes this far below the cut
    /// height [mm] (a bad voltage reading can drive it down).
    pub guard_below_mm: f64,
    /// ... or this far above it [mm].
    pub guard_above_mm: f64,
    /// Controller THC: wait after each move starts before correcting
    /// (firmware ticks, 0xCA p2).
    pub fw_delay: i32,
}

/// Who runs torch height control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThcMode {
    /// PlasmLogic reads the voltage and puts its Z correction on each move.
    #[default]
    Software,
    /// The controller's own THC moves Z (XY-only moves while cutting).
    Controller,
}

impl ThcMode {
    pub const ALL: [Self; 2] = [Self::Software, Self::Controller];
    pub fn label(self) -> &'static str {
        match self {
            Self::Software => "Software controlled",
            Self::Controller => "Controller controlled",
        }
    }
}

impl ThcConfig {
    /// Why controller THC can't run with these settings (None = it can).
    pub fn controller_thc_blocked(&self, dual_y: bool) -> Option<&'static str> {
        if !self.interface_enabled {
            Some("needs the Plasma Interface")
        } else if !self.plasma_start_rs485 {
            Some("the torch must fire through the Plasma Interface")
        } else if dual_y {
            Some("not with two Y motors (XY-only moves don't drive the second one)")
        } else {
            None
        }
    }

    /// Firmware THC rate (0xCA p4) from THC speed 0–100, as MyPlasm works it
    /// out: lower is faster.
    pub fn fw_rate(&self) -> i32 {
        let s = 100 - self.speed.min(100) as i32;
        (s * s / 100 + 10).max(2)
    }
    /// The torch is fired through the Plasma Interface (RS485), not OUT1.
    pub fn torch_via_rs485(&self) -> bool {
        self.interface_enabled && self.plasma_start_rs485
    }

    /// Factor for the firmware's arc-voltage scaling (0xCA `s1`): it reports
    /// `counts * factor / 8192` volts at the torch (counts of 3500 and up
    /// read 999).
    pub fn arc_scale_factor(&self) -> i32 {
        let f = self.arc_scale_exact();
        // 3499 * factor must fit the firmware's 32-bit multiply.
        f.round().clamp(1.0, 600_000.0) as i32
    }

    /// Highest torch voltage the interface can read with this divider.
    pub fn arc_max_volts(&self) -> f64 {
        3499.0 * self.arc_scale_exact() / ARC_SCALE_ONE as f64
    }

    /// The ratio is the RAW (HV, 1:1) terminal, not a divided output.
    /// THC is on and can work (needs the Plasma Interface).
    pub fn active(&self) -> bool {
        self.enabled && self.interface_enabled
    }

    pub fn raw_input(&self) -> bool {
        self.voltage_divider <= 1.0
    }

    /// 0xCA scale as MyPlasm sends it (USB capture 2026-12-12): 1:1 is the
    /// interface's ARC HV RAW terminal (its own divider inside): 590; a
    /// divided output on the DV terminal: 30 per ratio step (20:1 = 600).
    /// Times the calibration.
    fn arc_scale_exact(&self) -> f64 {
        let k = if self.raw_input() { ARC_SCALE_RAW } else { ARC_SCALE_PER_RATIO * self.voltage_divider };
        k * (self.voltage_calibration_pct / 100.0)
    }
}

/// 0xCA scale factor that leaves the interface's counts unchanged.
pub const ARC_SCALE_ONE: i32 = 8192;
/// MyPlasm's 0xCA scale for the RAW 1:1 terminal, and per ratio step on the
/// DV terminal (both at 100 % calibration).
pub const ARC_SCALE_RAW: f64 = 590.0;
pub const ARC_SCALE_PER_RATIO: f64 = 30.0;

impl Default for ThcConfig {
    fn default() -> Self {
        Self {
            interface_enabled: false,
            plasma_start_rs485: true,
            wait_arc_ok: false,
            voltage_divider: 1.0,
            voltage_calibration_pct: 100.0,
            voltage_min: 60.0,
            voltage_max: 200.0,
            speed: 90,
            anti_dive_pct: 8.0,
            arc_auto_restart: false,
            high_speed: false,
            restart_backup_mm: 3.0,
            restart_delay_ms: 500,
            restart_pierce_ms: 0,
            restart_max_per_path: 2,
            restart_max_per_job: 5,
            restart_limit_job: false,
            restart_skip_end_mm: 2.0,
            start_retries: 1,
            mode: ThcMode::Software,
            guard_below_mm: 3.0,
            guard_above_mm: 10.0,
            fw_delay: 20,
            enabled: true,
            target_volts: 0.0,
        }
    }
}

/// The interface's inputs: RAW (1:1) and the DV input at 20:1 or 50:1, the
/// ratios MyPlasm offers and the USB captures confirmed.
pub const VOLTAGE_DIVIDERS: [f64; 3] = [1.0, 20.0, 50.0];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeightSensing {
    pub ohmic: bool,
    pub ohmic_correction: f64,
    pub floating_switch: bool,
    pub switch_correction: f64,
    pub detection_height: f64,
    pub detection_speed: f64,
    pub z_initial_height: f64,
    pub transfer_height_max: f64,
    /// Second touch: lift this far after the first and touch again [mm];
    /// 0 = one touch.
    pub retouch_lift: f64,
    /// The two touches must agree within this [mm], else the job pauses.
    pub retouch_tol: f64,
    /// Lift off the plate [mm] when the probe already reads touching, or
    /// after the fast part of the search touched, before the slow touch.
    pub backoff: f64,
    /// Probe test: after the probe Z lifts this far above the plate found,
    /// to measure with a ruler and check the switch / ohmic correction [mm].
    pub test_lift: f64,
    /// Input the plate touch comes in on (ohmic / floating head): 4 =
    /// Material detect (INPUT_NAMES).
    pub probe_input: usize,
    /// External probe (a touch probe or other sensor) for the height map:
    /// its input, and how far the plate is above where it triggers [mm].
    pub ext_input: usize,
    pub ext_offset: f64,
}

impl Default for HeightSensing {
    fn default() -> Self {
        Self {
            ohmic: false,
            ohmic_correction: 0.254,
            floating_switch: false,
            switch_correction: 3.81,
            detection_height: 12.7,
            detection_speed: 508.0,
            z_initial_height: 30.0,
            transfer_height_max: 7.62,
            retouch_lift: 1.0,
            retouch_tol: 0.3,
            backoff: 3.0,
            test_lift: 10.0,
            probe_input: 4,
            ext_input: 6,
            ext_offset: 0.0,
        }
    }
}

/// Controller inputs, in terminal order on the MyPlasm board.
pub const INPUT_NAMES: [&str; 8] =
    ["Home X", "Home Y", "Home Z", "E-STOP", "Material detect", "Collision", "Input 1", "Input 2"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OutputMode {
    #[default]
    PlasmaOnOff,
    DuringWork,
    /// The scriber (saved as "Marker" from before the marker head existed).
    Marker,
    /// The marker pen head.
    Pen,
    Manual,
    Unused,
    /// Air solenoid: on while a job runs (pre- and post-flow are the plasma's own).
    Air,
}

impl IoConfig {
    /// Output number (1/2) that drives the scriber; OUT2 if none is set.
    pub fn marker_output(&self) -> u8 {
        if self.out1 == OutputMode::Marker {
            1
        } else {
            2
        }
    }

    /// Output number (1/2) that drives the marker pen; none if not set.
    pub fn pen_output(&self) -> Option<u8> {
        if self.out1 == OutputMode::Pen {
            Some(1)
        } else if self.out2 == OutputMode::Pen {
            Some(2)
        } else {
            None
        }
    }

    /// Outputs switched on for the whole job ("On during work").
    pub fn during_work_outputs(&self) -> Vec<u8> {
        [(1, self.out1), (2, self.out2)].into_iter().filter(|o| o.1 == OutputMode::DuringWork).map(|o| o.0).collect()
    }

    /// Outputs driving an air solenoid.
    pub fn air_outputs(&self) -> Vec<u8> {
        [(1, self.out1), (2, self.out2)].into_iter().filter(|o| o.1 == OutputMode::Air).map(|o| o.0).collect()
    }
}

/// What to do with the paths on one drawing layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LayerUse {
    #[default]
    Cut,
    /// Scriber.
    Mark,
    Skip,
    /// Marker pen.
    Pen,
}

impl LayerUse {
    pub const ALL: [Self; 4] = [Self::Cut, Self::Mark, Self::Pen, Self::Skip];
    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Plasma",
            Self::Mark => "Scribe",
            Self::Pen => "Marker",
            Self::Skip => "Off",
        }
    }
}

impl OutputMode {
    pub const ALL: [Self; 7] = [Self::PlasmaOnOff, Self::DuringWork, Self::Marker, Self::Pen, Self::Air, Self::Manual, Self::Unused];
    pub fn label(self) -> &'static str {
        match self {
            Self::PlasmaOnOff => "Plasma on/off",
            Self::DuringWork => "On during work",
            Self::Marker => "Scriber",
            Self::Pen => "Marker",
            Self::Air => "Air solenoid",
            Self::Manual => "Manual only",
            Self::Unused => "Not used",
        }
    }
}

/// What a general input (Input 1 / Input 2) does when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum InputMode {
    #[default]
    Unused,
    /// ARC OK signal from the plasma source (waited for after firing).
    ArcOk,
    /// Pause a running job / resume a paused one.
    Pause,
    /// Start the loaded job (or resume a paused one).
    Start,
    /// Start when idle, pause when running, resume when paused.
    StartPause,
    /// STOP: brake, torch off, job ends.
    Stop,
    /// Torch (OUT1) on while the input is held, when idle.
    TorchHold,
    /// Scriber output on while held, when idle.
    ScribeHold,
    /// Run macro number n (Settings → Macros).
    Macro(usize),
    /// Marker output on while held, when idle.
    MarkerHold,
}

impl InputMode {
    pub const ALL: [Self; 9] =
        [Self::Unused, Self::ArcOk, Self::Start, Self::Pause, Self::StartPause, Self::Stop, Self::TorchHold, Self::ScribeHold, Self::MarkerHold];
    pub fn label(self) -> &'static str {
        match self {
            Self::Unused => "Not used",
            Self::ArcOk => "ARC OK",
            Self::Pause => "Pause / resume",
            Self::Start => "Start",
            Self::StartPause => "Start / pause",
            Self::Stop => "STOP",
            Self::TorchHold => "Torch on (hold button)",
            Self::ScribeHold => "Scriber on (hold button)",
            Self::MarkerHold => "Marker on (hold button)",
            Self::Macro(_) => "Macro",
        }
    }
}

/// One step of a macro. Heights are work Z (the plate is 0).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MacroStep {
    /// Z up (down if negative) by mm.
    ZUp(f64),
    /// Z to this work height [mm].
    ZTo(f64),
    /// Z to the top of its travel.
    ZTop,
    /// Wait [ms].
    Wait(u32),
    /// Switch output n (1/2) on or off.
    Output(u8, bool),
    /// Move X/Y by this much [mm] at travel speed.
    MoveBy(f64, f64),
    /// Move the torch to this table (machine) X/Y [mm] at travel speed,
    /// whatever the work zero is (e.g. a park spot for unloading).
    GoTo(f64, f64),
    /// Switch I/O expander output n (1-based) on or off.
    ExpOutput(u8, bool),
    /// Wait until expander input n (1-based) is on (`true`) or off, at most
    /// this many ms; then the job pauses.
    ExpWait(u8, bool, u32),
    /// The steps up to the matching `Else` / `EndIf` run only if the input
    /// is on (`true`) or off when this step is reached.
    If(InSrc, bool),
    /// The steps up to `EndIf` run only if the `If` above was not true.
    Else,
    EndIf,
    /// Pause here (Resume carries on with the next step).
    Pause,
    /// Stop the job / macro here.
    Stop,
    /// Show warning screen n (Settings → Logic); the steps carry on.
    Warn(usize),
    /// Switch one of "My switches" on or off.
    SetVar(usize, bool),
    /// Home these axes (the machine homes, then the steps carry on).
    Home(HomeAxes),
}

/// Which axes a macro's Home step homes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeAxes {
    Z,
    X,
    Y,
    XY,
    All,
}

impl HomeAxes {
    pub const ALL: [HomeAxes; 5] = [HomeAxes::Z, HomeAxes::X, HomeAxes::Y, HomeAxes::XY, HomeAxes::All];
    pub fn label(self) -> &'static str {
        match self {
            HomeAxes::Z => "Z",
            HomeAxes::X => "X",
            HomeAxes::Y => "Y",
            HomeAxes::XY => "XY",
            HomeAxes::All => "XYZ (all)",
        }
    }
    /// The axes, in the homing order (empty = the order from the settings).
    pub fn axes(self) -> Vec<Axis> {
        match self {
            HomeAxes::Z => vec![Axis::Z],
            HomeAxes::X => vec![Axis::X],
            HomeAxes::Y => vec![Axis::Y],
            HomeAxes::XY => vec![Axis::X, Axis::Y],
            HomeAxes::All => vec![],
        }
    }
}

impl MacroStep {
    /// Wait for input and IF / ELSE / END IF: logic, which lives in Settings →
    /// Logic now. Old steps still run; new ones aren't offered.
    pub fn is_logic_kind(k: usize) -> bool {
        (8..=11).contains(&k)
    }
    pub const KINDS: [&'static str; 17] = [
        "Z up by",
        "Z to",
        "Z to top",
        "Wait",
        "Output",
        "Move XY by",
        "Go to X Y",
        "Expander out",
        "Wait for input",
        "IF input",
        "ELSE",
        "END IF",
        "Pause",
        "Stop",
        "Show warning",
        "Set flag",
        "Home",
    ];
    pub fn kind(&self) -> usize {
        match self {
            Self::ZUp(_) => 0,
            Self::ZTo(_) => 1,
            Self::ZTop => 2,
            Self::Wait(_) => 3,
            Self::Output(..) => 4,
            Self::MoveBy(..) => 5,
            Self::GoTo(..) => 6,
            Self::ExpOutput(..) => 7,
            Self::ExpWait(..) => 8,
            Self::If(..) => 9,
            Self::Else => 10,
            Self::EndIf => 11,
            Self::Pause => 12,
            Self::Stop => 13,
            Self::Warn(_) => 14,
            Self::SetVar(..) => 15,
            Self::Home(_) => 16,
        }
    }
    pub fn of_kind(k: usize) -> Self {
        match k {
            0 => Self::ZUp(10.0),
            1 => Self::ZTo(12.7),
            2 => Self::ZTop,
            3 => Self::Wait(500),
            4 => Self::Output(2, true),
            5 => Self::MoveBy(0.0, 0.0),
            6 => Self::GoTo(0.0, 0.0),
            7 => Self::ExpOutput(1, true),
            8 => Self::ExpWait(1, true, 5000),
            9 => Self::If(InSrc::default(), true),
            10 => Self::Else,
            11 => Self::EndIf,
            12 => Self::Pause,
            13 => Self::Stop,
            15 => Self::SetVar(0, true),
            16 => Self::Home(HomeAxes::All),
            _ => Self::Warn(0),
        }
    }
}

/// An input that logic (macro IF steps, input rules) can test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InSrc {
    /// Controller input, index in `INPUT_NAMES` (NC already applied).
    Controller(u8),
    /// I/O expander input n (1-based).
    Expander(u8),
    /// One of "My switches" (Settings → Logic), 0-based.
    Var(u8),
}

impl Default for InSrc {
    fn default() -> Self {
        InSrc::Controller(6) // Input 1
    }
}

impl InSrc {
    pub fn label(self, exp: &ExpanderConfig) -> String {
        match self {
            InSrc::Controller(i) => INPUT_NAMES.get(i as usize).map_or(format!("Input {i}"), |n| n.to_string()),
            InSrc::Expander(n) => format!("Expander {}", exp.in_name(n)),
            InSrc::Var(n) => format!("Flag {}", n as usize + 1),
        }
    }
    /// Every input logic can use: the controller's, then the expander's.
    pub fn all(exp: &ExpanderConfig) -> Vec<InSrc> {
        let mut v: Vec<InSrc> = (0..INPUT_NAMES.len() as u8).map(InSrc::Controller).collect();
        if exp.enabled {
            v.extend((1..=exp.inputs.len().min(EXP_MAX) as u8).map(InSrc::Expander));
        }
        v
    }
}

/// Names of the limit switch ends, in `LimitsConfig::ends` order.
pub const LIMIT_ENDS: [&str; 6] = ["X−", "X+", "Y−", "Y+", "Y2−", "Y2+"];

impl LimitsConfig {
    /// Axis (0 X, 1 Y) and direction (−1 / +1) of end `k`.
    pub fn end_axis(k: usize) -> (usize, f64) {
        (if k < 2 { 0 } else { 1 }, if k % 2 == 0 { -1.0 } else { 1.0 })
    }
}

/// One end of an axis: its limit switch, and optionally a second input
/// (e.g. on the expander) that trips it too, as a backup.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitEnd {
    pub main: Option<InSrc>,
    pub backup: Option<InSrc>,
}

impl LimitEnd {
    pub fn fitted(&self) -> bool {
        self.main.is_some() || self.backup.is_some()
    }
}

/// Limit switches at both ends of X and Y (and the second Y motor's side).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitsConfig {
    pub enabled: bool,
    /// X−, X+, Y−, Y+, Y2−, Y2+ (`LIMIT_ENDS`).
    pub ends: [LimitEnd; 6],
    /// "Measure the travel": speed towards the switches [mm/min].
    pub measure_speed: f64,
    /// … and how far to back off a switch once it trips [mm].
    pub backoff: f64,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self { enabled: true, ends: Default::default(), measure_speed: 600.0, backoff: 5.0 }
    }
}

impl MachineConfig {
    /// Machine X / Y coordinates move by (dx, dy): the soft limits and the
    /// park / F-key positions move with them, so they stay at the same
    /// places on the table.
    pub fn shift_xy(&mut self, dx: f64, dy: f64) {
        self.x.soft_min += dx;
        self.x.soft_max += dx;
        self.y.soft_min += dy;
        self.y.soft_max += dy;
        let mv = |p: &mut ParkPos| {
            if let Some(x) = &mut p.x {
                *x += dx;
            }
            if let Some(y) = &mut p.y {
                *y += dy;
            }
        };
        self.park.iter_mut().for_each(mv);
        self.fkeys.iter_mut().for_each(|k| mv(&mut k.pos));
    }
    /// The ready-made rule: the first job since the controller was switched
    /// on (connected) asks "Check the settings" with RUN / STOP and the
    /// material. Returns false if there is one already.
    pub fn add_first_job_check(&mut self) -> bool {
        let has = |c: &Cond| matches!(c, Cond::Group { items, .. } if items.contains(&Cond::State { state: MachState::FirstJob, is: true }));
        if self.rules.iter().any(|r| has(&r.when)) {
            return false;
        }
        self.warnings.push(WarningScreen {
            title: "Check the settings".into(),
            message: "First cut since the machine was switched on. Are the material, cut height and speed right?".into(),
            info: true,
            buttons: WarnButtons::RunStop,
            show_material: true,
            beep: true,
            ..Default::default()
        });
        let w = self.warnings.len() - 1;
        self.rules.push(Rule {
            name: "Check the settings (first job)".into(),
            when: Cond::Group {
                any: false,
                not: false,
                items: vec![Cond::State { state: MachState::FirstJob, is: true }, Cond::State { state: MachState::Starting, is: true }],
            },
            actions: vec![RuleAction::Warn(w)],
            ..Default::default()
        });
        true
    }
    /// The home switch at end `k` (`LIMIT_ENDS`), if homing uses switches
    /// and that end is the home side: it is that end's limit switch too.
    pub fn home_limit_input(&self, k: usize) -> Option<InSrc> {
        if !self.home_switches {
            return None;
        }
        let (axis, sign) = LimitsConfig::end_axis(k);
        if self.homing.corner.dirs()[axis] != sign as i32 {
            return None;
        }
        match k {
            0 | 1 => Some(InSrc::Controller(0)),
            2 | 3 => Some(InSrc::Controller(1)),
            _ => self.homing.dual_y.then_some(InSrc::Controller(self.homing.y2_input as u8)),
        }
    }

    /// The input that trips limit end `k`: its own switch, or the home
    /// switch on the home side. (Backup inputs are no longer used.)
    pub fn limit_inputs(&self, k: usize) -> Vec<InSrc> {
        self.limits.ends[k].main.or(self.home_limit_input(k)).into_iter().collect()
    }
}

/// What the machine is doing, for logic rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MachState {
    /// Nothing running or moving.
    Idle,
    /// Anything moving: jobs, jogs, go-tos, homing.
    Moving,
    /// Jogging or a go-to move.
    Jogging,
    Homing,
    /// Searching for the material (probe).
    Probing,
    /// A job (or macro) is running, not paused.
    Running,
    /// The torch is on.
    Cutting,
    Paused,
    /// A torch job is being started or resumed (checked at that moment).
    Starting,
    /// A job has just finished (not stopped): true once.
    Finished,
    /// E-STOP latched.
    EStop,
    /// X, Y and Z homed.
    Homed,
    /// A macro (or F-key / probe / trace) is running, not a job.
    MacroRunning,
    /// No job has been started since PlasmLogic connected to the controller
    /// (power on): with "Job starting" it can ask to check the settings.
    FirstJob,
    /// A limit switch is closed.
    LimitClosed,
    /// The controller is connected (not the simulator).
    Connected,
}

impl MachState {
    pub const ALL: [Self; 16] = [
        Self::Idle,
        Self::Moving,
        Self::Jogging,
        Self::Homing,
        Self::Probing,
        Self::Running,
        Self::Cutting,
        Self::Paused,
        Self::Starting,
        Self::Finished,
        Self::EStop,
        Self::Homed,
        Self::MacroRunning,
        Self::FirstJob,
        Self::LimitClosed,
        Self::Connected,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Moving => "Moving",
            Self::Jogging => "Jogging / go-to",
            Self::Homing => "Homing",
            Self::Probing => "Probing",
            Self::Running => "Job running",
            Self::Cutting => "Cutting (torch on)",
            Self::Paused => "Paused",
            Self::Starting => "Job starting / resuming",
            Self::Finished => "Job finished",
            Self::EStop => "E-STOP",
            Self::Homed => "Homed",
            Self::MacroRunning => "Macro running",
            Self::FirstJob => "First job since power on",
            Self::LimitClosed => "A limit switch closed",
            Self::Connected => "Controller connected",
        }
    }
}

/// A condition of a logic rule: an input, a machine state, or a group of
/// conditions (all / any of them), nested as deep as wanted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Cond {
    /// The input (NC already applied) is on (`on = true`) or off.
    Input { src: InSrc, on: bool },
    /// The machine is (`is = true`) or is not in this state.
    State { state: MachState, is: bool },
    /// One of your own on / off switches (`MachineConfig::vars`) is on / off.
    Var { n: usize, on: bool },
    /// An output is on / off: OUT1 / OUT2 (`exp = false`) or expander output n.
    Output { exp: bool, n: u8, on: bool },
    /// All of the items (`any = false`) or any of them. An empty "all"
    /// group is always true, an empty "any" group never. `not` turns the
    /// answer round: NOT ALL (NAND), NONE (NOR).
    Group {
        any: bool,
        #[serde(default)]
        not: bool,
        items: Vec<Cond>,
    },
}

impl Default for Cond {
    fn default() -> Self {
        Cond::Group { any: false, not: false, items: vec![] }
    }
}

impl Cond {
    /// True / false, with `leaf` answering inputs and states (`None` = can't
    /// tell now, which counts as false).
    pub fn eval(&self, leaf: &dyn Fn(&Cond) -> Option<bool>) -> bool {
        match self {
            Cond::Group { any, not, items } => {
                let v = if *any { items.iter().any(|c| c.eval(leaf)) } else { items.iter().all(|c| c.eval(leaf)) };
                v != *not
            }
            c => leaf(c).unwrap_or(false),
        }
    }
    /// Short text: "Air pressure OK is OFF and (Cutting or Paused)".
    pub fn describe(&self, exp: &ExpanderConfig) -> String {
        self.describe_with(exp, &[])
    }
    /// `describe` with the names of your own switches.
    pub fn describe_with(&self, exp: &ExpanderConfig, vars: &[LogicVar]) -> String {
        match self {
            Cond::Var { n, on } => format!("{} is {}", vars.get(*n).map_or(format!("flag {}", n + 1), |v| v.name.clone()), if *on { "ON" } else { "OFF" }),
            Cond::Input { src, on } => format!("{} is {}", src.label(exp), if *on { "ON" } else { "OFF" }),
            Cond::State { state, is } => format!("{}{}", if *is { "" } else { "not " }, state.label()),
            Cond::Output { exp: e, n, on } => {
                let name = if *e { format!("Expander {}", exp.out_name(*n)) } else { format!("OUT{n}") };
                format!("{name} is {}", if *on { "ON" } else { "OFF" })
            }
            Cond::Group { any, not, items } => {
                if items.is_empty() {
                    return if *any != *not { "never".into() } else { "always".into() };
                }
                if *not {
                    let inner = Cond::Group { any: *any, not: false, items: items.clone() }.describe_with(exp, vars);
                    return if *any { format!("none of ({inner})") } else { format!("not all of ({inner})") };
                }
                let parts: Vec<String> = items
                    .iter()
                    .map(|c| match c {
                        Cond::Group { items, .. } if items.len() > 1 => format!("({})", c.describe_with(exp, vars)),
                        _ => c.describe_with(exp, vars),
                    })
                    .collect();
                parts.join(if *any { " or " } else { " and " })
            }
        }
    }
}

/// What a logic rule does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuleAction {
    /// While the rule is true, jobs that fire the torch don't start or resume.
    BlockStart,
    /// When it comes true: pause a running job.
    Pause,
    /// When it comes true: stop everything.
    Stop,
    /// When it comes true: show warning screen n (index in `warnings`).
    Warn(usize),
    /// Controller output OUT1 / OUT2 (1-based) on / off.
    Output { n: u8, on: bool },
    /// Expander output n (1-based) on / off.
    ExpOutput { n: u8, on: bool },
    /// Run macro n (index) when the machine is free.
    Macro(usize),
    /// Switch one of your own switches on / off.
    SetVar { n: usize, on: bool },
}

impl RuleAction {
    pub const KINDS: [&'static str; 8] = ["Don't start / resume", "Pause the job", "Stop", "Show warning / ask", "Output", "Expander output", "Run macro", "Set flag"];
    pub fn kind(&self) -> usize {
        match self {
            Self::BlockStart => 0,
            Self::Pause => 1,
            Self::Stop => 2,
            Self::Warn(_) => 3,
            Self::Output { .. } => 4,
            Self::ExpOutput { .. } => 5,
            Self::Macro(_) => 6,
            Self::SetVar { .. } => 7,
        }
    }
    pub fn of_kind(k: usize) -> Self {
        match k {
            0 => Self::BlockStart,
            1 => Self::Pause,
            2 => Self::Stop,
            3 => Self::Warn(0),
            4 => Self::Output { n: 2, on: true },
            5 => Self::ExpOutput { n: 1, on: true },
            6 => Self::Macro(0),
            _ => Self::SetVar { n: 0, on: true },
        }
    }
}

/// "When <condition>: <actions>", with rules inside it that only apply
/// while this one is true (layers: "While cutting" → "air off → pause").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    pub when: Cond,
    pub actions: Vec<RuleAction>,
    pub children: Vec<Rule>,
    /// Acts only once the condition has held this long [ms] (0 = at once):
    /// a switch that flickers doesn't set it off.
    pub hold_ms: u32,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            name: "New rule".into(),
            enabled: true,
            when: Cond::Group { any: false, not: false, items: vec![Cond::Input { src: InSrc::default(), on: false }] },
            actions: vec![RuleAction::BlockStart, RuleAction::Pause],
            children: vec![],
            hold_ms: 0,
        }
    }
}

/// One rule after flattening the layers.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleNow {
    /// "Parent › Child".
    pub name: String,
    /// It and every rule it sits in are on and true.
    pub active: bool,
    pub actions: Vec<RuleAction>,
    pub hold_ms: u32,
}

/// Every rule (children after their parent), with whether it holds now.
pub fn eval_rules(rules: &[Rule], leaf: &dyn Fn(&Cond) -> Option<bool>) -> Vec<RuleNow> {
    fn walk(rules: &[Rule], leaf: &dyn Fn(&Cond) -> Option<bool>, parent: bool, prefix: &str, out: &mut Vec<RuleNow>) {
        for r in rules {
            let active = parent && r.enabled && r.when.eval(leaf);
            let name = if prefix.is_empty() { r.name.clone() } else { format!("{prefix} › {}", r.name) };
            out.push(RuleNow { name: name.clone(), active, actions: r.actions.clone(), hold_ms: r.hold_ms });
            walk(&r.children, leaf, active, &name, out);
        }
    }
    let mut out = vec![];
    walk(rules, leaf, true, "", &mut out);
    out
}

/// Input rule as build 5 saved it (one input; carried over on load).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct OldInputRule {
    name: String,
    enabled: bool,
    src: InSrc,
    when_on: bool,
    block_start: bool,
    running: String,
    warning: Option<usize>,
}

impl Default for OldInputRule {
    fn default() -> Self {
        Self { name: "Rule".into(), enabled: true, src: InSrc::default(), when_on: false, block_start: true, running: "Pause".into(), warning: None }
    }
}

impl OldInputRule {
    fn into_rule(self) -> Rule {
        let mut actions = vec![];
        if self.block_start {
            actions.push(RuleAction::BlockStart);
        }
        match self.running.as_str() {
            "Pause" => actions.push(RuleAction::Pause),
            "Stop" => actions.push(RuleAction::Stop),
            _ => {}
        }
        if let Some(w) = self.warning {
            actions.push(RuleAction::Warn(w));
        }
        Rule {
            name: self.name,
            enabled: self.enabled,
            when: Cond::Group { any: false, not: false, items: vec![Cond::Input { src: self.src, on: self.when_on }] },
            actions,
            children: vec![],
            hold_ms: 0,
        }
    }
}

/// A custom warning screen, shown by input rules and macro steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WarningScreen {
    pub title: String,
    pub message: String,
    /// Red (danger) instead of amber.
    pub danger: bool,
    /// Blue (information) instead of amber (when not `danger`).
    pub info: bool,
    /// The buttons: OK only, or RUN / STOP (a running job pauses; RUN
    /// carries on, STOP stops it).
    pub buttons: WarnButtons,
    /// Show the material preset in use (e.g. "check the settings").
    pub show_material: bool,
    /// Beep when it comes up.
    pub beep: bool,
    /// Close by itself after this many seconds (0 = stays until pressed;
    /// RUN / STOP screens always wait).
    pub close_after_s: u32,
}

impl Default for WarningScreen {
    fn default() -> Self {
        Self { title: "Warning".into(), message: String::new(), danger: false, info: false, buttons: WarnButtons::Ok, show_material: false, beep: false, close_after_s: 0 }
    }
}

/// Buttons of a warning screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WarnButtons {
    #[default]
    Ok,
    /// Ask: RUN carries on, STOP stops the job. A running job pauses while it is up.
    RunStop,
}

/// One of your own on / off switches for logic rules ("variables").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogicVar {
    pub name: String,
    /// On when PlasmLogic starts.
    pub start_on: bool,
}

impl Default for LogicVar {
    fn default() -> Self {
        Self { name: "Flag".into(), start_on: false }
    }
}

/// What an F-key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FKeyMode {
    #[default]
    Off,
    /// Go to a park position (Z first, then X/Y).
    Park,
    /// Run a macro.
    Macro,
}

/// F1–F12 on the keyboard (and the buttons in the Tools card).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FKey {
    pub mode: FKeyMode,
    /// Name on the button (empty = "Park" / the macro's name).
    pub label: String,
    pub pos: ParkPos,
    pub macro_idx: usize,
}

/// Top-down webcam on the gantry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraConfig {
    pub enabled: bool,
    /// Camera number (Windows order, 0 = first).
    pub device: u32,
    /// From the torch to the point under the crosshair [mm].
    pub offset: [f64; 2],
    /// Crosshair moved from the image centre [image pixels], to sit exactly
    /// over the point straight below the camera.
    pub cross_px: [f32; 2],
    pub flip_h: bool,
    pub flip_v: bool,
    /// Picture turned by 0 / 90 / 180 / 270 degrees clockwise.
    pub rotate: u16,
    /// Circle around the crosshair [image pixels], 0 = none.
    pub circle_px: f32,
    /// Picture controls set by hand (exposure, focus…); the rest stay as
    /// the camera has them.
    pub controls: Vec<CamControl>,
}

/// A webcam picture control: automatic, or a fixed value.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CamControl {
    /// "exposure", "focus", "white_balance"…
    pub key: String,
    pub auto: bool,
    pub value: i32,
}

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device: 0,
            offset: [0.0, 0.0],
            cross_px: [0.0, 0.0],
            flip_h: false,
            flip_v: false,
            rotate: 0,
            circle_px: 40.0,
            controls: vec![],
        }
    }
}

impl CameraConfig {
    /// Remember control `key` as set by hand.
    pub fn set_control(&mut self, key: &str, auto: bool, value: i32) {
        match self.controls.iter_mut().find(|c| c.key == key) {
            Some(c) => {
                c.auto = auto;
                c.value = value;
            }
            None => self.controls.push(CamControl { key: key.into(), auto, value }),
        }
    }
}

/// Main-window view choices (right-click a card).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    /// Debug window: raw inputs, counters, flags and the log (advanced).
    pub debug: bool,
    /// Card parts that are hidden ("tools.macros", …).
    pub hidden: Vec<String>,
    /// Button groups shown as large square buttons instead of a list.
    pub big: Vec<String>,
    /// Head point parts snap to ("Torch", "Laser", "Camera"); remembered.
    pub snap_head: String,
    /// Head the material outline (M) is marked with; empty = the snap head.
    pub outline_head: String,
    /// Program card: the Paths range box (right-click the card).
    pub show_path_range: bool,
    /// Head point of the position readout.
    pub head_point: String,
    /// Head that "Trace outline" runs round.
    pub trace_head: String,
    /// Where the webcam picture sits: "" = its own window, "left" / "right"
    /// = a card in that side column.
    pub cam_dock: String,
    /// Docked camera card: how many cards of the column come before it.
    pub cam_slot: usize,
    /// The camera picture was open when PlasmLogic closed (opens again).
    pub cam_open: bool,
    /// Where the camera window was (screen points), when not docked.
    pub cam_win: Option<[f32; 2]>,
    /// Picture zoom (1, 2, 5, 10).
    pub cam_zoom: f32,
    /// Settings shows every tab ("Advanced settings", Software tab); off =
    /// only the everyday ones, so nobody changes the machine set-up by mistake.
    pub advanced: bool,
    /// The ready-made "check the settings before the first job" rule was
    /// put in once (deleting it keeps it deleted).
    pub first_job_check: bool,
    /// The Height map card was put in an existing layout once.
    pub map_card: bool,
    /// First-run setup was done (or skipped).
    pub setup_done: bool,
    /// Draw where each head (torch, scriber, marker) can reach.
    pub show_head_areas: bool,
    /// Cards of the left / right side columns, top to bottom ("dro", "jog",
    /// … or "buttons:<id>"). Both empty = the standard layout.
    pub left_cards: Vec<String>,
    pub right_cards: Vec<String>,
    /// Your own button cards.
    pub button_cards: Vec<ButtonCard>,
    /// Cards can be moved, added and edited (Settings → Software, advanced).
    pub edit_layout: bool,
}

/// What a keyboard key does in the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyAction {
    JogXPlus,
    JogXMinus,
    JogYPlus,
    JogYMinus,
    JogZUp,
    JogZDown,
    /// Torch on while the key is held (when idle).
    TorchHold,
}

impl KeyAction {
    pub const ALL: [KeyAction; 7] = [Self::JogXPlus, Self::JogXMinus, Self::JogYPlus, Self::JogYMinus, Self::JogZUp, Self::JogZDown, Self::TorchHold];
    pub fn label(self) -> &'static str {
        match self {
            Self::JogXPlus => "Jog X+",
            Self::JogXMinus => "Jog X−",
            Self::JogYPlus => "Jog Y+",
            Self::JogYMinus => "Jog Y−",
            Self::JogZUp => "Jog Z up",
            Self::JogZDown => "Jog Z down",
            Self::TorchHold => "Torch on (hold key)",
        }
    }
}

/// A key (egui key name, e.g. "ArrowUp", "PageDown", "8") and what it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBind {
    pub action: KeyAction,
    pub key: String,
}

impl KeyBind {
    /// Arrows for X / Y, Page Up / Down for Z, no torch key.
    pub fn defaults() -> Vec<KeyBind> {
        [
            (KeyAction::JogXPlus, "ArrowRight"),
            (KeyAction::JogXMinus, "ArrowLeft"),
            (KeyAction::JogYPlus, "ArrowUp"),
            (KeyAction::JogYMinus, "ArrowDown"),
            (KeyAction::JogZUp, "PageUp"),
            (KeyAction::JogZDown, "PageDown"),
        ]
        .into_iter()
        .map(|(action, key)| KeyBind { action, key: key.into() })
        .collect()
    }
}

/// A card of your own buttons in a side column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ButtonCard {
    pub id: u32,
    pub title: String,
    /// Buttons side by side (1–6).
    pub per_row: u8,
    /// Button height [points].
    pub height: f32,
    pub buttons: Vec<CardButton>,
}

impl Default for ButtonCard {
    fn default() -> Self {
        Self { id: 0, title: "Buttons".into(), per_row: 2, height: 40.0, buttons: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CardButton {
    /// Empty = named after what it does.
    pub label: String,
    pub action: ButtonAction,
}

/// What a card button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ButtonAction {
    #[default]
    Nothing,
    /// Switch controller output 1 / 2 on / off.
    Output(u8),
    /// Switch expander output n (1-based) on / off.
    ExpOutput(u8),
    /// Switch flag n (0-based) on / off.
    Flag(usize),
    /// Run macro n (0-based).
    Macro(usize),
    /// Do what F-key n (0 = F1) does.
    FKey(usize),
}

impl UiPrefs {
    pub fn shown(&self, key: &str) -> bool {
        !self.hidden.iter().any(|h| h == key)
    }
    pub fn is_big(&self, key: &str) -> bool {
        self.big.iter().any(|h| h == key)
    }
    pub fn set(list: &mut Vec<String>, key: &str, on: bool) {
        list.retain(|h| h != key);
        if on {
            list.push(key.to_string());
        }
    }
}

/// What an I/O expander output follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExpOutMode {
    /// Switched by macros ("Expander out" steps), the gamepad or a click.
    #[default]
    Manual,
    /// A job (or macro) is running – e.g. the green tower light.
    Running,
    /// A job is paused – amber.
    Paused,
    /// Nothing running: ready / stopped – red.
    Idle,
    /// E-STOP is latched (until Unlock).
    EStop,
    /// Anything is moving: jobs, jogs, homing.
    Moving,
    Homing,
    /// On while the torch fires.
    Torch,
    /// Air solenoid: on with a job, off "Air off after" seconds after it.
    Air,
    /// On for 3 s when a job finishes (a buzzer or a flashing light).
    Finished,
}

impl ExpOutMode {
    pub const ALL: [Self; 10] = [
        Self::Manual,
        Self::Running,
        Self::Paused,
        Self::Idle,
        Self::EStop,
        Self::Moving,
        Self::Homing,
        Self::Torch,
        Self::Air,
        Self::Finished,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual / macros",
            Self::Running => "Job running",
            Self::Paused => "Job paused",
            Self::Idle => "Not running (stopped)",
            Self::EStop => "E-STOP",
            Self::Moving => "Machine moving",
            Self::Homing => "Homing",
            Self::Torch => "Torch on",
            Self::Air => "Air solenoid",
            Self::Finished => "Job finished (3 s)",
        }
    }
}

/// What an I/O expander input does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ExpInMode {
    /// Only shown (and usable by "Wait for input" macro steps).
    #[default]
    Show,
    /// Must be on to start a cut and to keep cutting (air pressure, a door,
    /// water level): a job will not start without it and pauses when it drops.
    Required,
    /// Like a general input: start, pause, STOP, a macro…
    Action(InputMode),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpOutput {
    pub name: String,
    pub mode: ExpOutMode,
    /// A manual output switched on goes off on STOP / E-STOP.
    pub off_on_stop: bool,
}

impl Default for ExpOutput {
    fn default() -> Self {
        Self { name: String::new(), mode: ExpOutMode::Manual, off_on_stop: true }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpInput {
    pub name: String,
    pub mode: ExpInMode,
    /// Normally closed: counts as on when the circuit opens.
    pub nc: bool,
}

/// Up to 32 outputs and 32 inputs on a USB serial board (Arduino, ESP32…)
/// running `firmware/expander` (protocol in firmware/expander/README.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpanderConfig {
    pub enabled: bool,
    /// "COM5", or "SIM" for a simulated board.
    pub port: String,
    pub baud: u32,
    pub outputs: Vec<ExpOutput>,
    pub inputs: Vec<ExpInput>,
    /// A job only starts with the board connected and talking, and pauses
    /// if it stops answering while cutting.
    pub required: bool,
}

/// Most outputs / inputs the protocol carries.
pub const EXP_MAX: usize = 32;

impl Default for ExpanderConfig {
    fn default() -> Self {
        let o = |name: &str, mode| ExpOutput { name: name.into(), mode, off_on_stop: true };
        Self {
            enabled: false,
            port: String::new(),
            baud: 115_200,
            required: false,
            outputs: vec![
                o("Green light", ExpOutMode::Running),
                o("Amber light", ExpOutMode::Paused),
                o("Red light", ExpOutMode::Idle),
                o("Buzzer", ExpOutMode::Finished),
                o("Relay 5", ExpOutMode::Manual),
                o("Relay 6", ExpOutMode::Manual),
                o("Relay 7", ExpOutMode::Manual),
                o("Relay 8", ExpOutMode::Manual),
            ],
            inputs: vec![
                ExpInput { name: "Air pressure OK".into(), mode: ExpInMode::Required, nc: false },
                ExpInput { name: "Input 2".into(), ..Default::default() },
                ExpInput { name: "Input 3".into(), ..Default::default() },
                ExpInput { name: "Input 4".into(), ..Default::default() },
            ],
        }
    }
}

impl ExpanderConfig {
    /// Name of output n (1-based) for lists.
    pub fn out_name(&self, n: u8) -> String {
        match self.outputs.get((n as usize).wrapping_sub(1)) {
            Some(o) if !o.name.is_empty() => format!("{n} {}", o.name),
            _ => format!("Output {n}"),
        }
    }
    pub fn in_name(&self, n: u8) -> String {
        match self.inputs.get((n as usize).wrapping_sub(1)) {
            Some(i) if !i.name.is_empty() => format!("{n} {}", i.name),
            _ => format!("Input {n}"),
        }
    }
    /// An output follows the air solenoid timing.
    pub fn has_air(&self) -> bool {
        self.enabled && self.outputs.iter().any(|o| o.mode == ExpOutMode::Air)
    }
}

/// A named list of steps, run from Settings → Macros or an input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Macro {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

impl Default for Macro {
    fn default() -> Self {
        Self { name: "New macro".into(), steps: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IoConfig {
    /// Input is normally-closed ("NEG(NC)" checkboxes), per `INPUT_NAMES`.
    pub inputs_nc: [bool; 8],
    pub out1: OutputMode,
    pub out2: OutputMode,
    pub in1: InputMode,
    pub in2: InputMode,
    /// E-STOP input stops everything and blocks motion while closed.
    pub use_estop: bool,
    /// Collision input (torch breakaway) pauses the job / stops a jog.
    pub use_collision: bool,
    /// A home switch closing outside homing stops all motion (the switches
    /// double as limit switches). Only with "Homing switches fitted".
    pub home_limits: bool,
    /// Pause the job when ARC OK (an input set to "ARC OK") drops while
    /// the torch is cutting.
    pub arc_loss_pause: bool,
}


impl Default for IoConfig {
    fn default() -> Self {
        Self {
            inputs_nc: [false; 8],
            out1: OutputMode::PlasmaOnOff,
            out2: OutputMode::DuringWork,
            in1: InputMode::Unused,
            in2: InputMode::Unused,
            use_estop: true,
            use_collision: true,
            home_limits: true,
            arc_loss_pause: true,
        }
    }
}

/// A park position. `None` leaves that axis where it is, except Z where
/// `None` means "top of travel" (MyPlasm's "max").
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ParkPos {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
}

pub const PARK_NAMES: [&str; 6] = ["F1", "F2", "F3", "F4", "Start", "Finish"];

/// Corner of the table the machine homes to (seen from the front).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HomeCorner {
    #[default]
    FrontLeft,
    FrontRight,
    BackLeft,
    BackRight,
}

impl HomeCorner {
    pub const ALL: [Self; 4] = [Self::FrontLeft, Self::FrontRight, Self::BackLeft, Self::BackRight];
    pub fn label(self) -> &'static str {
        match self {
            Self::FrontLeft => "Front left (X min, Y min)",
            Self::FrontRight => "Front right (X max, Y min)",
            Self::BackLeft => "Back left (X min, Y max)",
            Self::BackRight => "Back right (X max, Y max)",
        }
    }
    /// Direction of travel toward the switch: X, Y (−1 = toward min).
    pub fn dirs(self) -> [i32; 2] {
        match self {
            Self::FrontLeft => [-1, -1],
            Self::FrontRight => [1, -1],
            Self::BackLeft => [-1, 1],
            Self::BackRight => [1, 1],
        }
    }
}

/// Homing with switches (host-driven: PlasmLogic watches the inputs and stops).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HomingConfig {
    pub corner: HomeCorner,
    /// Z homes up to its switch (down if false).
    pub z_up: bool,
    /// Back off this far after touching a switch, before the slow touch and at the end [mm].
    pub backoff: f64,
    /// Slow (second) touch speed as % of the axis homing speed.
    pub slow_pct: f64,
    /// Second Y motor driven from the A output with its own switch: the
    /// gantry is squared while homing.
    pub dual_y: bool,
    /// Input (index in `INPUT_NAMES`) of the second Y switch.
    pub y2_input: usize,
    /// Both Y motors touch their switches at the same time, each stopping
    /// at its own (else one after the other).
    pub y_together: bool,
    /// The second Y motor turns the other way to the first (mounted mirrored).
    pub y2_reverse: bool,
    /// An axis that runs this far without finding its switch fails [mm]
    /// (0 = the axis travel + 50 mm).
    pub max_travel: f64,
    /// Two Y motors: once one switch closes, the other must close within
    /// this much more travel, else homing fails [mm].
    pub square_max: f64,
    /// A homing move the controller doesn't carry out (often right at the
    /// switch after power-up): back away this much more and try the axis
    /// again, up to twice [mm] (0 = off).
    pub retry_back: f64,
}

impl Default for HomingConfig {
    fn default() -> Self {
        Self { corner: HomeCorner::FrontLeft, z_up: true, backoff: 3.0, slow_pct: 15.0, dual_y: false, y2_input: 6, y2_reverse: false, y_together: true, max_travel: 0.0, square_max: 20.0, retry_back: 10.0 }
    }
}

/// "Extra individual functions" from the Functions tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Functions {
    pub pointing_ms: f64,
    pub pointing_mm: f64,
    pub next_sense_distance: f64,
    pub laser_offset: [f64; 2],
    pub scriber_offset: [f64; 2],
    pub scriber_height: f64,
    /// Z travel height for moves to and between marks (instead of the
    /// cut's travel height); 0 = use the travel height.
    pub scriber_travel_height: f64,
    /// Scriber fitted: off = scribe layers are skipped and not offered.
    pub scriber_enabled: bool,
    /// Marker pen head: same as the scriber, its own offset and output.
    pub marker_enabled: bool,
    pub marker_offset: [f64; 2],
    pub marker_height: f64,
    /// 0 = use the travel height.
    pub marker_travel_height: f64,
    pub delay_before_start_ms: u32,
    pub oxygen_mode: bool,
    pub milling_mode: bool,
    pub shorten_rotation: bool,
    pub x_reference_offset: f64,
    pub ohmic_blow_out: bool,
    pub sounds: bool,
    pub backlash_test_distance: f64,
}

impl Default for Functions {
    fn default() -> Self {
        Self {
            pointing_ms: 0.0,
            pointing_mm: 5.0,
            next_sense_distance: 0.0,
            laser_offset: [0.0; 2],
            scriber_offset: [0.0; 2],
            scriber_height: 12.7,
            scriber_travel_height: 0.0,
            scriber_enabled: true,
            marker_enabled: true,
            marker_offset: [0.0; 2],
            marker_height: 12.7,
            marker_travel_height: 0.0,
            delay_before_start_ms: 0,
            oxygen_mode: false,
            milling_mode: false,
            shorten_rotation: true,
            x_reference_offset: 203.2,
            ohmic_blow_out: false,
            sounds: false,
            backlash_test_distance: 2.54,
        }
    }
}

/// What a gamepad / USB controller button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadAction {
    /// Start the loaded job (or resume a paused one).
    Start,
    Stop,
    PauseResume,
    /// Start when idle, pause when running, resume when paused.
    StartPause,
    /// Plasma (the "Plasma on/off" output) on / off, when idle.
    PlasmaToggle,
    /// Plasma on while the button is held, when idle.
    PlasmaHold,
    Out1Toggle,
    Out2Toggle,
    /// Scriber output on / off, when idle.
    ScribeToggle,
    /// Marker output on / off, when idle.
    MarkerToggle,
    /// Jog while held.
    JogXPlus,
    JogXMinus,
    JogYPlus,
    JogYMinus,
    JogZPlus,
    JogZMinus,
    /// Jog speed ± 10 %.
    JogFaster,
    JogSlower,
    /// Home all axes (the order from the settings).
    HomeAll,
    /// Move the selected tool point (torch / laser / scribe) to work zero X/Y.
    GoToZero,
    /// Put work zero X/Y at the selected tool point.
    SetZeroXY,
    /// Clear a latched E-STOP once the button is released.
    Unlock,
    /// Run macro n (Settings → I/O & macros).
    Macro(usize),
    /// I/O expander output n (1-based) on / off.
    ExpToggle(u8),
    /// Jog wheel: one click either way (wheels that send button pulses).
    WheelPlus,
    WheelMinus,
    /// Jog wheel moves this axis.
    WheelAxisX,
    WheelAxisY,
    WheelAxisZ,
    /// Jog wheel: next step size (0.01 → 0.1 → 1 mm per click).
    WheelStep,
    /// F-key n (1-based): its park position or macro.
    FKey(u8),
}

impl PadAction {
    pub const ALL: [Self; 28] = [
        Self::Start,
        Self::Stop,
        Self::PauseResume,
        Self::StartPause,
        Self::PlasmaToggle,
        Self::PlasmaHold,
        Self::Out1Toggle,
        Self::Out2Toggle,
        Self::ScribeToggle,
        Self::MarkerToggle,
        Self::JogXPlus,
        Self::JogXMinus,
        Self::JogYPlus,
        Self::JogYMinus,
        Self::JogZPlus,
        Self::JogZMinus,
        Self::JogFaster,
        Self::JogSlower,
        Self::HomeAll,
        Self::GoToZero,
        Self::SetZeroXY,
        Self::Unlock,
        Self::WheelPlus,
        Self::WheelMinus,
        Self::WheelAxisX,
        Self::WheelAxisY,
        Self::WheelAxisZ,
        Self::WheelStep,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start job / resume",
            Self::Stop => "STOP",
            Self::PauseResume => "Pause / resume",
            Self::StartPause => "Start / pause / resume",
            Self::PlasmaToggle => "Torch on / off",
            Self::PlasmaHold => "Torch on (hold button)",
            Self::Out1Toggle => "Output 1 on / off",
            Self::Out2Toggle => "Output 2 on / off",
            Self::ScribeToggle => "Scriber on / off",
            Self::MarkerToggle => "Marker on / off",
            Self::JogXPlus => "Jog X+",
            Self::JogXMinus => "Jog X−",
            Self::JogYPlus => "Jog Y+",
            Self::JogYMinus => "Jog Y−",
            Self::JogZPlus => "Jog Z+ (up)",
            Self::JogZMinus => "Jog Z− (down)",
            Self::JogFaster => "Jog speed +10 %",
            Self::JogSlower => "Jog speed −10 %",
            Self::HomeAll => "Home all",
            Self::GoToZero => "Go to work zero",
            Self::SetZeroXY => "Set work zero X/Y here",
            Self::Unlock => "Unlock after E-STOP",
            Self::Macro(_) => "Macro",
            Self::ExpToggle(_) => "Expander output on / off",
            Self::WheelPlus => "Jog wheel +1 click",
            Self::WheelMinus => "Jog wheel −1 click",
            Self::WheelAxisX => "Jog wheel moves X",
            Self::WheelAxisY => "Jog wheel moves Y",
            Self::WheelAxisZ => "Jog wheel moves Z",
            Self::WheelStep => "Jog wheel step size",
            Self::FKey(_) => "F-key",
        }
    }
}

/// One button → action. `button` is a code of the controller type:
/// Xbox: bit number of the XInput buttons (0–15), 16 = LT, 17 = RT.
/// Other controllers: 0–31 = button 1–32, 32–35 = hat up / right / down / left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PadBind {
    pub button: u8,
    pub action: PadAction,
}

/// What a controller axis (stick, trigger, wheel) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AxisUse {
    #[default]
    Off,
    JogX,
    JogY,
    JogZ,
    /// A jog wheel (MPG) that reports its position as an axis: each change
    /// moves the wheel axis by clicks × step.
    Wheel,
}

impl AxisUse {
    pub const ALL: [Self; 5] = [Self::Off, Self::JogX, Self::JogY, Self::JogZ, Self::Wheel];
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Not used",
            Self::JogX => "Jog X",
            Self::JogY => "Jog Y",
            Self::JogZ => "Jog Z",
            Self::Wheel => "Jog wheel (MPG)",
        }
    }
}

/// Controller axis → use. Axis numbers: Xbox 0 left X, 1 left Y, 2 right X,
/// 3 right Y, 4 LT, 5 RT; other controllers 0 X, 1 Y, 2 Z, 3 R, 4 U, 5 V.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxisBind {
    pub axis: u8,
    pub use_: AxisUse,
    pub invert: bool,
}

/// Which kind of controller is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PadSource {
    /// Xbox and other XInput controllers.
    #[default]
    XInput,
    /// Any Windows game controller: other gamepads, joysticks, USB button
    /// boxes and pendants that show up as a game controller.
    Generic,
}

/// A jog wheel (MPG pendant) that is its own USB game controller, apart
/// from the gamepad. Steps and counts are `GamepadConfig::wheel_steps` /
/// `wheel_counts` (shared with a wheel on the gamepad).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JogWheelConfig {
    pub enabled: bool,
    /// Windows game controller id; `None` = the first one found.
    pub device: Option<u32>,
    /// Controller axis that is the wheel (0 X, 1 Y, 2 Z, 3 R, 4 U, 5 V);
    /// `None` = the wheel sends button pulses.
    pub axis: Option<u8>,
    pub invert: bool,
    /// Button codes for: +1 click, −1 click, wheel moves X, Y, Z, step size
    /// (`WHEEL_NO_BUTTON` = not used).
    pub buttons: [u8; 6],
}

pub const WHEEL_NO_BUTTON: u8 = 255;

impl Default for JogWheelConfig {
    fn default() -> Self {
        Self { enabled: false, device: None, axis: None, invert: false, buttons: [WHEEL_NO_BUTTON; 6] }
    }
}

impl JogWheelConfig {
    pub fn button(&self, i: usize) -> Option<u8> {
        self.buttons.get(i).copied().filter(|&b| b != WHEEL_NO_BUTTON)
    }
}

pub const WHEEL_BUTTONS: [&str; 6] =
    ["Wheel +1 click", "Wheel −1 click", "Wheel moves X", "Wheel moves Y", "Wheel moves Z", "Next step size"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamepadConfig {
    pub enabled: bool,
    pub type2: bool,
    pub source: PadSource,
    /// Generic controller to read (Windows joystick id); `None` = the first found.
    pub generic_id: Option<u32>,
    /// Sticks jog: left stick X/Y, right stick (Xbox) or `generic_z_axis` Z.
    pub sticks_jog: bool,
    /// Generic controllers: axis that jogs Z (0 none, 1 Z, 2 R, 3 U, 4 V).
    pub generic_z_axis: u8,
    pub xinput: Vec<PadBind>,
    pub generic: Vec<PadBind>,
    /// What each controller axis does (sticks jogging, a wheel).
    pub xinput_axes: Vec<AxisBind>,
    pub generic_axes: Vec<AxisBind>,
    /// Jog wheel as an axis: counts the axis value moves over its whole
    /// range (−1..1); one count = one click.
    pub wheel_counts: f64,
    /// Jog wheel step sizes [mm per click], cycled by "Jog wheel step size".
    pub wheel_steps: [f64; 3],
}

impl GamepadConfig {
    pub fn axes(&self) -> &Vec<AxisBind> {
        match self.source {
            PadSource::XInput => &self.xinput_axes,
            PadSource::Generic => &self.generic_axes,
        }
    }
    pub fn axes_mut(&mut self) -> &mut Vec<AxisBind> {
        match self.source {
            PadSource::XInput => &mut self.xinput_axes,
            PadSource::Generic => &mut self.generic_axes,
        }
    }
    pub fn binds(&self) -> &Vec<PadBind> {
        match self.source {
            PadSource::XInput => &self.xinput,
            PadSource::Generic => &self.generic,
        }
    }
    pub fn binds_mut(&mut self) -> &mut Vec<PadBind> {
        match self.source {
            PadSource::XInput => &mut self.xinput,
            PadSource::Generic => &mut self.generic,
        }
    }
}

impl Default for GamepadConfig {
    fn default() -> Self {
        use PadAction::*;
        let b = |button, action| PadBind { button, action };
        Self {
            enabled: false,
            type2: true,
            source: PadSource::XInput,
            generic_id: None,
            sticks_jog: true,
            generic_z_axis: 2,
            // D-pad jogs, B STOP, Y pause, Start, LB/RB jog speed.
            xinput: vec![
                b(0, JogYPlus),
                b(1, JogYMinus),
                b(2, JogXMinus),
                b(3, JogXPlus),
                b(13, Stop),
                b(15, PauseResume),
                b(4, Start),
                b(8, JogSlower),
                b(9, JogFaster),
            ],
            // Hat jogs; buttons are learned with Listen.
            generic: vec![b(32, JogYPlus), b(34, JogYMinus), b(35, JogXMinus), b(33, JogXPlus)],
            xinput_axes: vec![
                AxisBind { axis: 0, use_: AxisUse::JogX, invert: false },
                AxisBind { axis: 1, use_: AxisUse::JogY, invert: false },
                AxisBind { axis: 3, use_: AxisUse::JogZ, invert: false },
            ],
            generic_axes: vec![
                AxisBind { axis: 0, use_: AxisUse::JogX, invert: false },
                AxisBind { axis: 1, use_: AxisUse::JogY, invert: false },
                AxisBind { axis: 3, use_: AxisUse::JogZ, invert: false },
            ],
            wheel_counts: 256.0,
            wheel_steps: [0.01, 0.1, 1.0],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineConfig {
    pub x: AxisConfig,
    pub y: AxisConfig,
    pub z: AxisConfig,
    pub a: Option<AxisConfig>,
    pub thc: ThcConfig,
    pub sensing: HeightSensing,
    pub io: IoConfig,
    pub functions: Functions,
    pub gamepad: GamepadConfig,
    /// Jog wheel pendant on its own (Settings → Jog wheel).
    pub jog_wheel: JogWheelConfig,
    /// USB I/O expander (relays, tower lights, sensors).
    pub expander: ExpanderConfig,
    /// F1–F4, Start, Finish (see `PARK_NAMES`).
    pub park: [ParkPos; 6],
    /// Bends up to this angle [°] are taken at full speed (constant cut speed).
    pub corner_full_speed_deg: f64,
    /// How hard sharper corners slow down: 0 = never, 1 = gentle, 4 = strong.
    pub corner_slowdown: f64,
    /// Z nudge while a job runs (Z jog keys / buttons) [mm a press]; 0 = off.
    pub run_z_step: f64,
    pub soft_limits: bool,
    /// A released jog slows down at the axes' acceleration (else the
    /// controller's own, harder brake).
    pub jog_gentle_stop: bool,
    /// Gentle stop: at most this far after letting go [mm], from full speed.
    /// A short tap (not up to speed yet) stops in a tenth of it.
    pub jog_stop_mm: f64,
    /// Position readouts count up from the home corner (X / Y read away
    /// from it, so they never go negative on the bed).
    pub count_from_home: bool,
    /// After homing X / Y, work X / Y 0 is put where the head point is.
    pub zero_xy_on_home: bool,
    pub home_switches: bool,
    pub homing_sequence: Vec<Axis>,
    pub homing: HomingConfig,
    /// Objects smaller than this use cutting speed 2 [mm].
    pub speed2_below_size: f64,
    /// Kerf width [mm]: cut lines are offset by half of it (Cut path tab).
    pub kerf: f64,
    pub imperial_display: bool,
    pub language: String,
    pub auto_connect: bool,
    /// Allow jogging/running on a real controller. Off until the motion
    /// protocol has been verified on hardware (docs/PROTOCOL.md).
    pub allow_hw_motion: bool,
    /// Colour theme of the GUI (name from the theme list; unknown = default).
    pub theme: String,
    /// Jogs and "go to" moves run at the axes' safety speed until the
    /// machine has been homed (only with homing switches fitted).
    pub safe_speed_until_homed: bool,
    /// Macros (Settings → Macros); inputs can run them too.
    pub macros: Vec<Macro>,
    /// Steps run at pierce height just before the torch fires.
    pub before_fire: Vec<MacroStep>,
    /// Steps run right after the torch goes off at the end of each cut.
    pub after_cut: Vec<MacroStep>,
    /// Steps run once when a job has finished (not when it is stopped).
    pub job_end: Vec<MacroStep>,
    /// Steps run at scriber height before the scriber / marker output
    /// switches on, for every marking path.
    pub scribe_before: Vec<MacroStep>,
    /// Steps run right after the scriber switches off at the end of each mark.
    pub scribe_after: Vec<MacroStep>,
    /// Steps run once when all the marking is done, before the plasma cuts
    /// start (or the job finishes).
    pub scribe_end: Vec<MacroStep>,
    /// The same three for the marker pen.
    pub marker_before: Vec<MacroStep>,
    pub marker_after: Vec<MacroStep>,
    pub marker_end: Vec<MacroStep>,
    /// Go to the Start park position (`park[4]`) when a job starts.
    pub park_at_start: bool,
    /// Go to the Finish park position (`park[5]`) when a job has finished.
    pub park_at_finish: bool,
    /// F1–F12: park positions or macros.
    pub fkeys: [FKey; 12],
    /// Logic rules (Settings → Logic), nested.
    pub rules: Vec<Rule>,
    /// Custom warning screens (Settings → Logic).
    pub warnings: Vec<WarningScreen>,
    /// Your own on / off switches, set by rules and read by rules.
    pub vars: Vec<LogicVar>,
    pub camera: CameraConfig,
    /// Limit switches at both ends of X / Y.
    pub limits: LimitsConfig,
    /// Main-window view choices.
    pub ui: UiPrefs,
    /// Height map (touch-off grid) settings.
    pub height_map: crate::heightmap::HeightMapCfg,
    /// Machine Z counts from the home switch (0 there, like Mach): set on
    /// files from before this; older files are converted on loading.
    pub z_from_switch: bool,
    /// Kept this far [mm] inside the soft limits when checking a job's
    /// reach (head areas, the work area warning).
    pub safety_margin: f64,
    /// Asked before Settings opens; empty = no password.
    pub settings_password: String,
    /// Keyboard keys for jogging and the torch (Settings → Controllers).
    pub keys: Vec<KeyBind>,
}

impl Default for MachineConfig {
    fn default() -> Self {
        let y = AxisConfig { soft_max: 2_540.0, ..AxisConfig::default() };
        let z = AxisConfig {
            mm_per_rev: 6.35,
            steps_per_rev: 800,
            max_speed: 2_540.0,
            jog_speed: 1_016.0,
            safe_speed: 508.0,
            accel: 300.0,
            // Like Mach: 0 at the home switch on top, down is negative.
            soft_min: -101.6,
            soft_max: 0.0,
            homing_speed: 508.0,
            ..AxisConfig::default()
        };
        let mut park = [ParkPos::default(); 6];
        park[1].z = Some(-100.6);
        Self {
            x: AxisConfig::default(),
            y,
            z,
            a: None,
            thc: ThcConfig::default(),
            sensing: HeightSensing::default(),
            io: IoConfig::default(),
            functions: Functions::default(),
            gamepad: GamepadConfig { enabled: true, ..GamepadConfig::default() },
            jog_wheel: JogWheelConfig::default(),
            expander: ExpanderConfig::default(),
            park,
            corner_full_speed_deg: 30.0,
            corner_slowdown: 2.0,
            run_z_step: 0.2,
            soft_limits: false,
            jog_gentle_stop: true,
            jog_stop_mm: 10.0,
            count_from_home: true,
            zero_xy_on_home: false,
            home_switches: false,
            homing_sequence: vec![Axis::Z, Axis::X, Axis::Y],
            homing: HomingConfig::default(),
            speed2_below_size: 25.4,
            kerf: 1.5,
            imperial_display: false,
            language: "English".into(),
            auto_connect: true,
            allow_hw_motion: false,
            theme: "High contrast".into(),
            safe_speed_until_homed: true,
            macros: vec![
                Macro { name: "Lift Z 20 mm".into(), steps: vec![MacroStep::ZUp(20.0)] },
                Macro { name: "Z to top".into(), steps: vec![MacroStep::ZTop] },
            ],
            before_fire: vec![],
            after_cut: vec![],
            job_end: vec![],
            scribe_before: vec![],
            scribe_after: vec![],
            scribe_end: vec![],
            marker_before: vec![],
            marker_after: vec![],
            marker_end: vec![],
            park_at_start: false,
            park_at_finish: false,
            fkeys: Default::default(),
            rules: vec![],
            warnings: vec![],
            vars: vec![],
            camera: CameraConfig::default(),
            limits: LimitsConfig::default(),
            ui: UiPrefs::default(),
            height_map: Default::default(),
            z_from_switch: true,
            safety_margin: 5.0,
            settings_password: String::new(),
            keys: KeyBind::defaults(),
        }
    }
}

impl MachineConfig {
    /// Move every machine Z setting down by `d` (soft limits, park and
    /// F-key positions).
    pub fn shift_z(&mut self, d: f64) {
        self.z.soft_min -= d;
        self.z.soft_max -= d;
        for p in &mut self.park {
            if let Some(z) = &mut p.z {
                *z -= d;
            }
        }
        for k in &mut self.fkeys {
            if let Some(z) = &mut k.pos.z {
                *z -= d;
            }
        }
    }

    /// Machine Z of the home switch (top or bottom of Z).
    pub fn z_switch(&self) -> f64 {
        if self.homing.z_up { self.z.soft_max } else { self.z.soft_min }
    }
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Self::from_toml(&std::fs::read_to_string(path)?)
    }

    /// Parse a machine.toml, carrying older layouts over: the F1–F4 park
    /// positions become F-keys; the generic controller's Z axis choice
    /// becomes an axis mapping.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let mut c: Self = toml::from_str(text)?;
        let table: toml::Table = toml::from_str(text)?;
        if !table.contains_key("fkeys") {
            for i in 0..4 {
                c.fkeys[i] = FKey { mode: FKeyMode::Park, label: String::new(), pos: c.park[i], macro_idx: 0 };
            }
        }
        let pad = table.get("gamepad").and_then(|g| g.as_table());
        if pad.is_some_and(|g| !g.contains_key("generic_axes")) {
            // generic_z_axis: 0 none, 1 Z, 2 R, 3 U, 4 V → axis 2..5.
            let z = c.gamepad.generic_z_axis;
            c.gamepad.generic_axes.retain(|b| b.use_ != AxisUse::JogZ);
            if (1..=4).contains(&z) {
                c.gamepad.generic_axes.push(AxisBind { axis: z + 1, use_: AxisUse::JogZ, invert: false });
            }
        }
        // Before build 14 machine Z counted up from the bottom: now 0 is the
        // home switch (like Mach).
        if !table.contains_key("z_from_switch") {
            let d = c.z_switch();
            c.shift_z(d);
            c.z_from_switch = true;
        }
        // Build 5 input rules (one input each) become nested rules.
        if let Some(rules) = table.get("rules").and_then(|r| r.as_array()) {
            for (i, r) in rules.iter().enumerate() {
                let Some(t) = r.as_table() else { continue };
                if t.contains_key("src") && !t.contains_key("when") {
                    if let (Ok(old), Some(slot)) = (r.clone().try_into::<OldInputRule>(), c.rules.get_mut(i)) {
                        *slot = old.into_rule();
                    }
                }
            }
        }
        Ok(c)
    }
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(write_safely(path, &toml::to_string_pretty(self)?)?)
    }
    pub fn axis(&self, a: Axis) -> Option<&AxisConfig> {
        match a {
            Axis::X => Some(&self.x),
            Axis::Y => Some(&self.y),
            Axis::Z => Some(&self.z),
            Axis::A => self.a.as_ref(),
        }
    }
    /// Bed size from the X/Y soft limits [mm].
    pub fn bed(&self) -> (f64, f64) {
        (self.x.soft_max - self.x.soft_min, self.y.soft_max - self.y.soft_min)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LeadKind {
    None,
    /// Straight, square to the cut line.
    Line,
    /// Quarter arc, tangent to the cut line (smoothest entry).
    #[default]
    Arc,
}

impl LeadKind {
    pub const ALL: [Self; 3] = [Self::None, Self::Line, Self::Arc];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Off",
            Self::Line => "Line",
            Self::Arc => "Arc",
        }
    }
}

/// What to do with holes smaller than `CutParams::small_hole_size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SmallHoleMode {
    /// Cut them like any other hole.
    #[default]
    Cut,
    /// Scribe a + and the hole's circle (to drill later).
    Scribe,
    /// One plasma pierce at the centre: a small hole, no contour.
    Peck,
}

impl Functions {
    /// Whether a choice that needs the scriber / marker head can be offered.
    pub fn has(&self, scriber: bool, marker: bool) -> bool {
        (!scriber || self.scriber_enabled) && (!marker || self.marker_enabled)
    }
}

impl OutputMode {
    /// Fitted heads allow it (Scriber / Marker outputs need that head).
    pub fn fitted(self, f: &Functions) -> bool {
        f.has(self == Self::Marker, self == Self::Pen)
    }
}

impl InputMode {
    pub fn fitted(self, f: &Functions) -> bool {
        f.has(self == Self::ScribeHold, self == Self::MarkerHold)
    }
}

impl PadAction {
    pub fn fitted(self, f: &Functions) -> bool {
        f.has(self == Self::ScribeToggle, self == Self::MarkerToggle)
    }
}

impl SmallHoleMode {
    pub fn fitted(self, f: &Functions) -> bool {
        f.has(self == Self::Scribe, false)
    }
}

impl SmallHoleMode {
    pub const ALL: [Self; 3] = [Self::Cut, Self::Scribe, Self::Peck];
    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Scribe => "Scribe + and circle",
            Self::Peck => "Peck centre",
        }
    }
}

/// Lead-in or lead-out. `length` = how far from the cut line it starts/ends.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeadSpec {
    pub kind: LeadKind,
    pub length: f64,
}

impl Default for LeadSpec {
    fn default() -> Self {
        Self { kind: LeadKind::Arc, length: 3.0 }
    }
}

/// Per-material process parameters (MyPlasm main window / `store\par_*`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CutParams {
    pub name: String,
    pub cut_speed: f64,       // mm/min
    pub cut_speed2: f64,      // mm/min, small objects
    pub cut_height: f64,      // mm
    pub pierce_height: f64,   // mm
    pub pierce_time_ms: u32,
    pub floating_height: f64, // mm (travel height)
    pub lead_in: LeadSpec,
    pub lead_out: LeadSpec,
    /// Cut outlines clockwise and holes counter-clockwise, so the clean side
    /// of the arc faces the part (standard clockwise-swirl plasma torches).
    pub auto_direction: bool,
    /// Offset cut lines by half the kerf, away from the part.
    pub kerf_comp: bool,
    /// Feed for marking / engraving layers [mm/min].
    pub mark_speed: f64,
    /// Holes up to this size (largest width, i.e. the diameter) [mm] ...
    pub small_hole_size: f64,
    /// ... are cut, scribed or pecked.
    pub small_hole_mode: SmallHoleMode,
    /// Only true circles are scribed / pecked; other small shapes are cut.
    pub small_hole_round_only: bool,
    /// Keep cutting this far past the end of a path before the torch goes
    /// off [mm], so it never stands still with the arc on (blow-out).
    /// Closed contours follow their own line round again over the start
    /// (then the lead-out, if any); open paths go on straight. 0 = off.
    pub run_on: f64,
    /// Older presets carried the kerf and THC (now machine settings): read
    /// once to carry them over, never written.
    #[serde(rename = "kerf", skip_serializing)]
    pub old_kerf: Option<f64>,
    #[serde(rename = "thc_enabled", skip_serializing)]
    pub old_thc_enabled: Option<bool>,
    #[serde(rename = "thc_voltage", skip_serializing)]
    pub old_thc_voltage: Option<f64>,
}

impl Default for CutParams {
    fn default() -> Self {
        Self {
            name: "Default".into(),
            cut_speed: 2_540.0,
            cut_speed2: 1_270.0,
            cut_height: 2.54,
            pierce_height: 5.08,
            pierce_time_ms: 500,
            floating_height: 12.7,
            // MyPlasm defaults: lead-in on (3.0 mm), lead-out off (0.8 mm).
            lead_in: LeadSpec { kind: LeadKind::Arc, length: 3.0 },
            lead_out: LeadSpec { kind: LeadKind::None, length: 0.8 },
            auto_direction: true,
            kerf_comp: true,
            mark_speed: 2_000.0,
            small_hole_size: 5.0,
            small_hole_mode: SmallHoleMode::Cut,
            small_hole_round_only: true,
            run_on: 2.0,
            old_kerf: None,
            old_thc_enabled: None,
            old_thc_voltage: None,
        }
    }
}

impl CutParams {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
    }
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(write_safely(path, &toml::to_string_pretty(self)?)?)
    }
}

/// Write a settings file so a crash or power cut mid-write can't lose it:
/// a new file first, the old one kept as `.bak`, then swapped in.
pub fn write_safely(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    if path.exists() {
        let _ = std::fs::copy(path, path.with_extension("toml.bak"));
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scale MyPlasm sends for each ratio; 1:1 (RAW) reads cut voltages.
    #[test]
    fn divider_scales_up_to_torch_volts() {
        let mut t = ThcConfig { voltage_divider: 50.0, ..Default::default() };
        // What MyPlasm sends (USB capture): 20:1 = 600, 1:1 (RAW) = 590,
        // 1:1 at 50 % = 295.
        t.voltage_divider = 20.0;
        assert_eq!(t.arc_scale_factor(), 600);
        t.voltage_divider = 50.0;
        assert_eq!(t.arc_scale_factor(), 1500);
        assert!((t.arc_max_volts() - 640.7).abs() < 1.0, "{}", t.arc_max_volts());
        t.voltage_divider = 1.0;
        assert_eq!(t.arc_scale_factor(), 590);
        assert!((t.arc_max_volts() - 252.0).abs() < 1.0, "RAW reads cut voltages: {}", t.arc_max_volts());
        t.voltage_calibration_pct = 50.0;
        assert_eq!(t.arc_scale_factor(), 295);
    }
    #[test]
    fn nand_and_nor_groups() {
        let v = |on| Cond::Var { n: 0, on };
        let leaf = |c: &Cond| match c {
            Cond::Var { on, .. } => Some(*on), // the flag is "on": Var{on:true} holds
            _ => None,
        };
        let g = |any, not, items| Cond::Group { any, not, items };
        // true, false
        assert!(!g(false, false, vec![v(true), v(false)]).eval(&leaf), "AND");
        assert!(g(false, true, vec![v(true), v(false)]).eval(&leaf), "NAND");
        assert!(g(true, false, vec![v(true), v(false)]).eval(&leaf), "OR");
        assert!(!g(true, true, vec![v(true), v(false)]).eval(&leaf), "NOR");
        assert!(g(true, true, vec![v(false)]).eval(&leaf), "NOR of all false");
        assert_eq!(g(true, true, vec![v(true)]).describe(&ExpanderConfig::default()), "none of (flag 1 is ON)");
    }

    #[test]
    fn safe_write_keeps_a_backup() {
        let d = std::env::temp_dir().join(format!("ng-safe-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("machine.toml");
        write_safely(&p, "a = 1").unwrap();
        write_safely(&p, "a = 2").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 2");
        assert_eq!(std::fs::read_to_string(d.join("machine.toml.bak")).unwrap(), "a = 1");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn config_roundtrips_and_tolerates_missing_fields() {
        let c = MachineConfig::default();
        let s = toml::to_string_pretty(&c).unwrap();
        assert_eq!(toml::from_str::<MachineConfig>(&s).unwrap(), c);
        let partial: MachineConfig = toml::from_str("[x]\nmm_per_rev = 50.0\n").unwrap();
        assert_eq!(partial.x.mm_per_rev, 50.0);
        assert_eq!(partial.y, c.y);
        let mut m = c.clone();
        m.io.in1 = InputMode::Macro(1);
        m.before_fire = vec![MacroStep::Output(2, true), MacroStep::Wait(300), MacroStep::MoveBy(1.0, -2.0)];
        m.job_end = vec![MacroStep::ZTop, MacroStep::GoTo(10.0, 1200.0)];
        m.gamepad.generic.push(PadBind { button: 4, action: PadAction::Macro(1) });
        m.gamepad.generic_id = Some(2);
        m.gamepad.xinput.push(PadBind { button: 14, action: PadAction::ExpToggle(3) });
        m.expander.inputs[1].mode = ExpInMode::Action(InputMode::Macro(0));
        m.after_cut = vec![MacroStep::ExpOutput(5, true), MacroStep::ExpWait(1, true, 3000)];
        let s = toml::to_string_pretty(&m).unwrap();
        assert_eq!(toml::from_str::<MachineConfig>(&s).unwrap(), m, "{s}");
    }

    #[test]
    fn home_switches_are_the_limits_on_the_home_side() {
        let mut m = MachineConfig::default();
        assert!(m.limits.enabled, "limits on by default");
        m.home_switches = false;
        assert!((0..6).all(|k| m.limit_inputs(k).is_empty()));
        m.home_switches = true;
        m.homing.corner = HomeCorner::BackLeft; // X min, Y max
        m.homing.dual_y = true;
        m.homing.y2_input = 7;
        let ins: Vec<Vec<InSrc>> = (0..6).map(|k| m.limit_inputs(k)).collect();
        assert_eq!(ins[0], vec![InSrc::Controller(0)], "X− = Home X");
        assert!(ins[1].is_empty());
        assert!(ins[2].is_empty());
        assert_eq!(ins[3], vec![InSrc::Controller(1)], "Y+ = Home Y");
        assert_eq!(ins[5], vec![InSrc::Controller(7)], "Y2+ = the second Y switch");
        // A switch picked by hand on the home side replaces it; backups are ignored.
        m.limits.ends[0] = LimitEnd { main: Some(InSrc::Expander(1)), backup: Some(InSrc::Expander(2)) };
        m.limits.ends[3].backup = Some(InSrc::Expander(3));
        assert_eq!(m.limit_inputs(0), vec![InSrc::Expander(1)]);
        assert_eq!(m.limit_inputs(3), vec![InSrc::Controller(1)]);
    }

    #[test]
    fn build5_settings_roundtrip_and_old_files_carry_over() {
        // New settings survive a save / load.
        let mut m = MachineConfig::default();
        m.fkeys[6] = FKey { mode: FKeyMode::Macro, label: "Air".into(), pos: ParkPos::default(), macro_idx: 2 };
        m.rules.push(Rule {
            name: "While cutting".into(),
            when: Cond::Group { any: false, not: false, items: vec![Cond::State { state: MachState::Cutting, is: true }] },
            actions: vec![],
            children: vec![Rule {
                name: "Air".into(),
                when: Cond::Group {
                    any: true,
                    not: false,
                    items: vec![
                        Cond::Input { src: InSrc::Expander(3), on: false },
                        Cond::Group { any: false, not: false, items: vec![Cond::Input { src: InSrc::Controller(7), on: true }, Cond::State { state: MachState::Paused, is: false }] },
                    ],
                },
                actions: vec![RuleAction::Pause, RuleAction::Warn(0), RuleAction::ExpOutput { n: 2, on: true }, RuleAction::Macro(1)],
                ..Default::default()
            }],
            ..Default::default()
        });
        m.ui.snap_head = "Camera".into();
        m.ui.cam_dock = "left".into();
        m.ui.cam_slot = 2;
        m.limits.enabled = true;
        m.limits.ends[1] = LimitEnd { main: Some(InSrc::Controller(6)), backup: Some(InSrc::Expander(4)) };
        m.limits.ends[5].backup = Some(InSrc::Expander(2));
        m.camera.set_control("exposure", false, -6);
        m.camera.set_control("focus", true, 0);
        m.camera.set_control("exposure", false, -5);
        assert_eq!(m.camera.controls.len(), 2);
        m.warnings.push(WarningScreen { title: "Air pressure low".into(), message: "Check the compressor".into(), danger: true, ..Default::default() });
        m.camera = CameraConfig { enabled: true, offset: [55.0, -20.5], rotate: 90, ..Default::default() };
        m.ui.hidden.push("tools.thc".into());
        m.ui.big.push("tools.macros".into());
        m.gamepad.xinput_axes.push(AxisBind { axis: 4, use_: AxisUse::Wheel, invert: true });
        m.macros.push(Macro { name: "if".into(), steps: vec![MacroStep::If(InSrc::Controller(7), false), MacroStep::Warn(0), MacroStep::Pause, MacroStep::Else, MacroStep::Stop, MacroStep::EndIf] });
        let s = toml::to_string_pretty(&m).unwrap();
        assert_eq!(MachineConfig::from_toml(&s).unwrap(), m, "{s}");

        // An older file: park F1–F4 become F-keys, the generic Z axis
        // choice becomes an axis mapping.
        let old = "[[park]]\nx = 10.0\n[[park]]\n[[park]]\n[[park]]\ny = 5.0\n[[park]]\n[[park]]\n\n[gamepad]\ngeneric_z_axis = 1\n";
        let c = MachineConfig::from_toml(old).unwrap();
        assert_eq!(c.fkeys[0].mode, FKeyMode::Park);
        assert_eq!(c.fkeys[0].pos.x, Some(10.0));
        assert_eq!(c.fkeys[3].pos.y, Some(5.0));
        assert_eq!(c.fkeys[4].mode, FKeyMode::Off);
        let z: Vec<_> = c.gamepad.generic_axes.iter().filter(|b| b.use_ == AxisUse::JogZ).collect();
        assert_eq!(z.len(), 1);
        assert_eq!(z[0].axis, 2, "Z axis of the controller");
    }

    #[test]
    fn build5_input_rules_become_nested_rules_and_layers_evaluate() {
        let old = "[[rules]]\nname = \"Air\"\nenabled = true\nsrc = { Expander = 3 }\nwhen_on = false\nblock_start = true\nrunning = \"Stop\"\nwarning = 1\n";
        let c = MachineConfig::from_toml(old).unwrap();
        assert_eq!(c.rules.len(), 1);
        let r = &c.rules[0];
        assert_eq!(r.name, "Air");
        assert_eq!(r.when, Cond::Group { any: false, not: false, items: vec![Cond::Input { src: InSrc::Expander(3), on: false }] });
        assert_eq!(r.actions, vec![RuleAction::BlockStart, RuleAction::Stop, RuleAction::Warn(1)]);

        // Parent "cutting" with a child "air off": the child only holds
        // while the parent does.
        let rules = vec![Rule {
            name: "Cutting".into(),
            when: Cond::Group { any: false, not: false, items: vec![Cond::State { state: MachState::Cutting, is: true }] },
            actions: vec![],
            children: vec![Rule { name: "Air off".into(), ..Default::default() }],
            ..Default::default()
        }];
        let look = |cutting: bool, input1: bool| {
            move |c: &Cond| match c {
                Cond::State { state: MachState::Cutting, is } => Some(cutting == *is),
                Cond::Input { src: InSrc::Controller(6), on } => Some(input1 == *on),
                _ => None,
            }
        };
        let now = eval_rules(&rules, &look(true, false));
        assert_eq!(now.iter().map(|r| r.active).collect::<Vec<_>>(), vec![true, true]);
        assert_eq!(now[1].name, "Cutting › Air off");
        let now = eval_rules(&rules, &look(false, false));
        assert_eq!(now.iter().map(|r| r.active).collect::<Vec<_>>(), vec![false, false], "not cutting: the child is off");
        let now = eval_rules(&rules, &look(true, true));
        assert_eq!(now.iter().map(|r| r.active).collect::<Vec<_>>(), vec![true, false]);
        assert_eq!(rules[0].children[0].when.describe(&ExpanderConfig::default()), "Input 1 is OFF");
    }
    #[test]
    fn old_z_settings_count_from_the_switch_after_loading() {
        let mut old = MachineConfig::default();
        old.z.soft_min = 20.0;
        old.z.soft_max = 101.6;
        old.park[1].z = Some(30.0);
        let mut text = toml::to_string_pretty(&old).unwrap();
        text = text.lines().filter(|l| !l.starts_with("z_from_switch")).collect::<Vec<_>>().join("\n");
        let c = MachineConfig::from_toml(&text).unwrap();
        assert!(c.z_from_switch);
        assert!((c.z.soft_max - 0.0).abs() < 1e-9, "switch on top is 0");
        assert!((c.z.soft_min + 81.6).abs() < 1e-9, "slats 81.6 below it");
        assert!((c.park[1].z.unwrap() + 71.6).abs() < 1e-9);
        // Saved again it stays put.
        let again = MachineConfig::from_toml(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(again.z.soft_min, c.z.soft_min);
    }

    /// Writes every first-install default to the file in MP_DEFAULTS_OUT
    /// (`cargo test -p mp-core write_defaults -- --ignored`).
    #[test]
    #[ignore]
    fn write_defaults() {
        let Some(out) = std::env::var_os("MP_DEFAULTS_OUT") else { return };
        let m = toml::to_string_pretty(&MachineConfig::default()).unwrap();
        let p = toml::to_string_pretty(&CutParams::default()).unwrap();
        std::fs::write(out, format!("# ===== machine.toml (Settings) =====\n\n{m}\n\n# ===== Cut settings (material preset) =====\n\n{p}")).unwrap();
    }
}
