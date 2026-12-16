//! Machine worker thread. Owns the controller connection (or the offline
//! motion simulator), runs jobs and jogs, and publishes a `MachineState`
//! snapshot that the GUI reads every frame. The GUI never blocks on USB.

use crate::homing::{Homing, Tick};
use crate::expander::{ExpLink, ExpView, Expander};
use mp_core::config::{eval_rules, Axis, Cond, ExpInMode, ExpOutMode, InSrc, InputMode, LimitsConfig, MachState, MachineConfig, RuleAction, RuleNow, EXP_MAX, LIMIT_ENDS};
use mp_core::toolpath::Op;
use mp_device::command::{Command, Diag, QUEUE_HIGH_WATER};
use mp_device::driver::{MachineDriver, StockDriver};
use mp_device::frame::LinkStats;
use mp_device::transport::{FtdiTransport, Transport, DESCRIPTION};
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Input numbers (see `INPUT_NAMES`).
const IN_ESTOP: usize = 3;
const IN_COLLISION: usize = 5;
const IN_GENERAL: [usize; 2] = [6, 7];

/// Longest the worker spends streaming a job in one tick, so positions and
/// the screen keep updating while thousands of commands go out.
const STREAM_BUDGET: Duration = Duration::from_millis(20);
/// Commands kept queued during a height-controlled cut (each ~40 ms):
/// short, so a THC correction reaches the torch within ~0.2 s.
const THC_QUEUE: u16 = 4;
/// Commands kept queued on cuts while Z nudges are on.
const NUDGE_QUEUE: u16 = 12;
/// Most THC correction either way from the programmed cut height [mm].
const THC_RANGE_MM: f64 = 10.0;
/// Plasma Interface: longest wait for the arc after firing before the job pauses.
const ARC_TIMEOUT: Duration = Duration::from_secs(3);
/// The arc-lost screen.
const ARC_LOST_TEXT: &str = "Arc went out. Job paused. Check consumables, air and ground clamp, then Resume.";
/// Simulated limit switches sit this far past the soft limits [mm].
const SIM_LIMIT_OVER: f64 = 5.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Offline,
    Connected { firmware: String },
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Idle,
    Jogging,
    Running,
    Paused,
    Homing,
}

#[derive(Debug, Clone)]
pub struct MachineState {
    pub link: Link,
    /// Machine coordinates [mm].
    pub pos: [f64; 3],
    pub run: RunState,
    pub torch: bool,
    /// OUT1 pin (the torch too, unless the Plasma Interface fires it).
    pub out1: bool,
    pub out2: bool,
    pub feed: f64,
    pub op_index: usize,
    pub op_total: usize,
    pub elapsed: Duration,
    pub queue: u16,
    pub stats: LinkStats,
    pub event: u8,
    /// All of X, Y and Z homed.
    pub homed: bool,
    /// X, Y, Z homed since connecting.
    pub homed_axes: [bool; 3],
    /// Counts finished homings; home_done = the axes the last one homed.
    pub home_seq: u32,
    pub home_done: [bool; 3],
    /// E-STOP was hit: motion is blocked until the user unlocks (and the
    /// input is released).
    pub estop: bool,
    /// The E-STOP input itself is active right now.
    pub estop_input: bool,
    /// A probe for the material is running.
    pub probing: bool,
    /// Backlash test running: (axis, cycles so far).
    pub backlash: Option<(usize, u32)>,
    /// Seconds until the air solenoid goes off.
    pub air_off_in: Option<f64>,
    /// Requests from the general inputs that the GUI carries out (start the
    /// loaded job, run a macro): the sequence number goes up for each.
    pub input_seq: u64,
    pub input_action: InputMode,
    pub log: VecDeque<String>,
    /// Controller flags / inputs / RS485 (real controller only, ~10 Hz).
    pub diag: Option<Diag>,
    /// Arc voltage and height control (simulation).
    pub thc: Option<crate::thc::ThcView>,
    /// Simulated inputs forced on from the I/O card (bit per input).
    pub sim_inputs: u8,
    /// USB I/O expander.
    pub exp: ExpView,
    /// A warning screen to show (index in `cfg.warnings`): the sequence
    /// number goes up each time one is asked for.
    pub warn_seq: u64,
    pub warn_idx: usize,
    /// A built-in warning (e.g. the arc was lost): title, text; the
    /// sequence number goes up for each one.
    pub notice: (String, String),
    pub notice_seq: u64,
    /// Goes up with every STOP / Esc.
    pub stop_seq: u64,
    /// Paused in the middle of a cut (the torch was on): the RESUME button
    /// asks whether to carry on there or start the path again.
    pub paused_cut: bool,
    /// THC target taken from the arc (the voltage, and a number that goes
    /// up each time): the Torch height card puts it in the target box.
    pub thc_learned: (f64, u64),
    /// Last material probe: machine Z of the plate top; the sequence number
    /// goes up for each probe that found it.
    pub probe_seq: u64,
    pub probe_z: f64,
    /// Every plate found since the last start: machine X, Y, plate Z (the
    /// height map is made from these).
    pub probe_pts: Vec<[f64; 3]>,
    /// Z nudged by hand in the running job [mm].
    pub z_nudge: f64,
    /// Logic rules (flattened, parents first) that hold now.
    pub rules_active: Vec<bool>,
    /// Your own logic switches (Settings → Logic), now.
    pub vars: Vec<bool>,
    /// Limit switches closed now (X−, X+, Y−, Y+, Y2−, Y2+).
    pub limits: [bool; 6],
    /// "Measure the travel" is running.
    pub measuring: bool,
    /// Last travel measured: X and Y (machine position of the − and +
    /// switches); the sequence number goes up each time.
    pub travel: [Option<(f64, f64)>; 2],
    pub travel_seq: u64,
    /// While finding the bed size: the end being driven to, and where each
    /// end's switch was found so far.
    pub measure_end: Option<usize>,
    pub measure_found: [Option<f64>; 6],
    /// Why the last bed-size run stopped early ("" = it finished).
    pub measure_err: String,
    /// Debug: raw step counters (X, Y, Z, A) and the counters at machine 0.
    pub steps: [i32; 4],
    pub origin: [i32; 4],
    /// Debug: way each axis was going when its limit switch closed.
    pub limit_dir: [i8; 3],
    /// Debug: waiting for the controller to come to rest; commands waiting for it.
    pub braking: bool,
    pub deferred: usize,
    /// Debug: forced controller inputs (bit per input), expander outputs
    /// forced on, forced off, expander inputs forced closed.
    pub forced_in: u8,
    pub exp_forced: [u32; 3],
}

impl Default for MachineState {
    fn default() -> Self {
        Self {
            link: Link::Offline,
            home_seq: 0,
            home_done: [false; 3],
            pos: [0.0, 0.0, 30.0],
            run: RunState::Idle,
            torch: false,
            out1: false,
            out2: false,
            feed: 0.0,
            op_index: 0,
            op_total: 0,
            elapsed: Duration::ZERO,
            queue: 0,
            stats: LinkStats::default(),
            event: 0,
            homed: false,
            homed_axes: [false; 3],
            estop: std::env::var_os("PLASMLOGIC_DEMO_ESTOP").is_some(),
            estop_input: false,
            probing: false,
            backlash: None,
            air_off_in: None,
            input_seq: 0,
            input_action: InputMode::Unused,
            log: VecDeque::new(),
            diag: None,
            thc: None,
            sim_inputs: 0,
            exp: ExpView::default(),
            warn_seq: 0,
            warn_idx: 0,
            notice: (String::new(), String::new()),
            notice_seq: 0,
            stop_seq: 0,
            paused_cut: false,
            thc_learned: (0.0, 0),
            probe_seq: 0,
            probe_pts: vec![],
            z_nudge: 0.0,
            probe_z: 0.0,
            rules_active: vec![],
            vars: vec![],
            limits: [false; 6],
            measuring: false,
            travel: [None, None],
            travel_seq: 0,
            measure_end: None,
            measure_found: [None; 6],
            measure_err: String::new(),
            steps: [0; 4],
            origin: [0; 4],
            limit_dir: [0; 3],
            braking: false,
            deferred: 0,
            forced_in: 0,
            exp_forced: [0; 3],
        }
    }
}

#[derive(Debug)]
pub enum Cmd {
    Connect,
    Disconnect,
    /// Continuous jog in direction `dir` (unit components) at `feed` mm/min.
    JogStart { dir: [f64; 3], feed: f64 },
    JogStop,
    /// Step jog (a jog step size picked): a move like `MoveTo`, but
    /// ignored while the machine is still moving.
    StepJog { target: [Option<f64>; 3], feed: f64 },
    /// Absolute move; `None` keeps that axis.
    MoveTo { target: [Option<f64>; 3], feed: f64 },
    /// Run `ops` (machine coordinates) from op `start_at`. `work_z` is the
    /// machine Z of the plate (work Z 0) the heights were planned for; a
    /// material probe moves every later height by what it finds.
    Run { ops: Vec<Op>, start_at: usize, work_z: f64, label: String },
    Pause,
    /// Carry on (mid-cut: up, probe the plate again, pierce, carry on).
    Resume,
    /// Paused mid-cut: go back and cut the whole path again.
    ResumePathStart,
    Stop,
    Output { n: u8, on: bool },
    /// Home these axes in this order (empty = the order from the settings).
    Home(Vec<Axis>),
    /// Move `axis` back and forth by `dist` mm until STOP (backlash test).
    Backlash { axis: usize, dist: f64, feed: f64 },
    /// Clear a latched E-STOP (only once the input is released).
    Unlock,
    SetConfig(Box<MachineConfig>),
    SimSpeed(f64),
    /// Arc voltage THC holds for the next job (material preset; 0 = take the
    /// voltage once the arc settles).
    ThcTarget(f64),
    /// Simulation: cut over an uneven plate (hills and valleys).
    SimPlate(bool),
    /// Simulation: force input `n` (0-based) on or off, like pressing a
    /// switch.
    SimInput { n: usize, on: bool },
    /// Switch one of your own logic switches by hand.
    SetVar { n: usize, on: bool },
    /// I/O expander output n (1-based) on / off (outputs set to Manual).
    ExpOutput { n: u8, on: bool },
    /// Simulated expander: input n (1-based) closed / open.
    SimExpInput { n: u8, on: bool },
    /// Expander on / off, port and speed (Settings, before Save: connect to try it).
    ExpanderPort { enabled: bool, port: String, baud: u32 },
    /// Debug: treat controller input n (0-based) as closed (only while idle;
    /// a job or homing releases it). Simulation: closes the switch.
    ForceInput { n: usize, on: bool },
    /// Debug: expander output n (1-based) forced on / off, or back to its mode.
    ForceExpOutput { n: u8, to: Option<bool> },
    /// Debug: treat expander input n (1-based) as closed.
    ForceExpInput { n: u8, on: bool },
    /// Debug: release everything forced.
    ReleaseForced,
    /// Height map that jobs follow (None = off).
    HeightMap(Option<mp_core::heightmap::HeightMap>),
    /// Raise (+) / lower (−) the torch by this much for the rest of the
    /// running job [mm].
    ZNudge(f64),
    /// Simulation: the arc goes out now (tests ARC auto restart).
    SimArcLoss,
    /// Drive slowly onto each limit switch of X and Y and report where they
    /// are (the biggest sheet the machine can take).
    MeasureTravel,
    /// Move the machine coordinates of X and Y by (dx, dy) [mm]: the machine
    /// stays put, its readout changes (the bed made to start at 0).
    ShiftXY { dx: f64, dy: f64 },
}

/// "Measure the travel": the limit switch ends still to find.
struct Measure {
    todo: VecDeque<usize>,
    /// End being looked for now, and whether we are backing off it.
    end: Option<usize>,
    backing: bool,
    found: [Option<f64>; 6],
    /// Where the seek started (gives up after a long way).
    from: f64,
    /// Back-off moves made for this end (a switch that stays closed gets
    /// moved further off, a few times).
    tries: u32,
}

/// ARC auto restarts used so far in a job.
#[derive(Debug, Default, Clone, Copy)]
struct Restarts {
    job: u32,
    path: Option<usize>,
    on_path: u32,
}

impl Restarts {
    /// Use one restart on contour `path`, or say why there is none left.
    fn take(&mut self, cfg: &mp_core::config::ThcConfig, path: usize) -> Result<String, String> {
        let on_path = if self.path == Some(path) { self.on_path } else { 0 };
        if on_path >= cfg.restart_max_per_path {
            return Err(format!("{on_path} restart(s) on this contour already"));
        }
        if cfg.restart_limit_job && self.job >= cfg.restart_max_per_job {
            return Err(format!("{} restart(s) in this job already", self.job));
        }
        self.path = Some(path);
        self.on_path = on_path + 1;
        self.job += 1;
        Ok(if cfg.restart_limit_job {
            format!("restart {} of {} on this contour, {} of {} in the job", self.on_path, cfg.restart_max_per_path, self.job, cfg.restart_max_per_job)
        } else {
            format!("restart {} of {} on this contour", self.on_path, cfg.restart_max_per_path)
        })
    }
}

/// A cutting move being simulated.
#[derive(Debug, Clone, Copy)]
struct SimCut {
    /// Programmed speed [mm/s].
    feed: f64,
    thc: bool,
    /// Speed allowed at its end (corner into the next cut) [mm/s].
    v_end: f64,
}



impl Drop for Worker {
    fn drop(&mut self) {
        // PlasmLogic is closing or this thread crashed: torch off, stop any motion.
        if let Some(d) = &mut self.hw {
            let _ = d.halt();
        }
    }
}

/// Where the machine was, saved while connected, so a reconnect or a power
/// cut keeps the position. The controller's step counters start at 0 on
/// power-up and can't be set, so PlasmLogic keeps the origin itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedPos {
    /// Step counters at machine 0.
    pub origin: [i32; 4],
    /// Step counters when saved.
    pub steps: [i32; 4],
    /// X, Y, Z homed.
    pub homed: [bool; 3],
    /// Saved with Z counting from the home switch (build 14 on).
    #[serde(default)]
    pub z_from_switch: bool,
}

impl SavedPos {
    pub fn load(path: &std::path::Path) -> Option<Self> {
        toml::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }
    pub fn save(&self, path: &std::path::Path) {
        if let Ok(s) = toml::to_string(self) {
            if let Some(d) = path.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(path, s);
        }
    }

    /// Origin and homed axes to use after connecting, with step counters
    /// `now`. `kept_power`: the controller still has a parameter set loaded,
    /// so it stayed on and its counters are still good.
    pub fn restore(&self, now: [i32; 4], kept_power: bool) -> ([i32; 4], [bool; 3], &'static str) {
        if kept_power && now == self.steps {
            (self.origin, self.homed, "Position kept")
        } else if kept_power {
            // Moved since (another program): the counters still count from
            // the same zero, but don't trust the homing.
            (self.origin, [false; 3], "Position kept. Machine moved while PlasmLogic was off, home to be sure.")
        } else {
            // Power was cut: the counters restarted at 0. Take it that the
            // machine did not move.
            let o = std::array::from_fn(|i| now[i].wrapping_sub(self.steps[i]).wrapping_add(self.origin[i]));
            (o, [false; 3], "Controller was off. Position kept from last time, home to be sure.")
        }
    }
}

pub struct Machine {
    tx: Sender<Cmd>,
    state: Arc<Mutex<MachineState>>,
}

impl Machine {
    pub fn spawn(cfg: MachineConfig, repaint: impl Fn() + Send + 'static) -> Self {
        Self::spawn_with(cfg, None, repaint)
    }

    /// `pos_file`: where the position is kept between runs.
    pub fn spawn_with(cfg: MachineConfig, pos_file: Option<std::path::PathBuf>, repaint: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(MachineState::default()));
        let mut w = Worker::new(cfg, state.clone(), rx, Box::new(repaint));
        w.pos_saved = pos_file.as_deref().and_then(SavedPos::load);
        w.sim_sheet = crate::thc::SimSheet::random();
        w.pos_file = pos_file;
        w.load_last_pos();
        let st2 = state.clone();
        std::thread::Builder::new()
            .name("machine".into())
            .spawn(move || {
                // A crash in here: the worker's Drop has stopped the
                // controller; tell the screen.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.run())).is_err() {
                    let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                    s.link = Link::Error("PlasmLogic's machine part crashed – the machine was stopped. Restart PlasmLogic and send the crash file.".into());
                    s.run = RunState::Idle;
                }
            })
            .expect("spawn machine thread");
        Self { tx, state }
    }
    /// The command line (the crash handler stops the machine through it).
    pub fn sender(&self) -> mpsc::Sender<Cmd> {
        self.tx.clone()
    }
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
    pub fn state(&self) -> MachineState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct Program {
    ops: Vec<Op>,
    idx: usize,
    wait_until: Option<Instant>,
    homing: bool,
    started: Instant,
    label: String,
    /// Index in the job of each op (empty: the same).
    map: Vec<usize>,
}

/// A job streaming to the real controller. It is compiled in chunks that end
/// at each material probe: the probe runs host-side, and the heights after it
/// follow the plate it found.
struct HwJob {
    label: String,
    /// Job ops in machine coordinates (all of them, for progress and resume).
    orig: Vec<Op>,
    /// Ops being run (the job, or what is left of it after a pause).
    ops: Vec<Op>,
    /// Index in `orig` of each op in `ops`.
    map: Vec<usize>,
    /// First op of `ops` not compiled yet.
    next_op: usize,
    /// Machine Z of work Z 0 the job was planned for.
    work_z: f64,
    /// Plate found by the last probe minus `work_z` [mm].
    z_shift: f64,
    probe: Option<Homing>,
    /// Firmware commands of the current chunk, tagged with their op in `ops`.
    cmds: Vec<(Command, usize)>,
    sent: usize,
    started: Instant,
    /// Index into `cmds` of the command being executed (best estimate).
    executing: usize,
    pausing: bool,
    paused: bool,
    /// Op of `orig` to continue from after a pause.
    paused_at: Option<usize>,
    /// Polls in a row with the same position and an empty queue.
    still: u32,
    last_steps: [i32; 4],
    /// Plasma Interface torch fired at this time: streaming waits for its
    /// arc (flag 0x1000) before going on.
    arc_wait: Option<Instant>,
    /// Waiting for an expander input ("Wait for input" step) until then.
    exp_wait: Option<Instant>,
    /// The arc went out: once stopped, restart instead of pausing.
    restart_pending: bool,
    /// Ticks at rest while pausing with the braking flag still set.
    brake_rest: u16,
    /// Plasma Interface: times the torch was fired again because no arc came.
    arc_tries: u32,
    /// ... and when to fire again (the torch is off until then).
    arc_retry_at: Option<Instant>,
    /// A wait (pierce delay, macro "Wait") the host is timing: until then.
    dwell_until: Option<Instant>,
    /// THC on the controller: the Z target last sent on a height-controlled
    /// cut (with the correction on it), when the cut started (arc settling),
    /// the last control step and the measured XY speed [mm/s].
    thc_z: Option<i32>,
    thc_since: Option<Instant>,
    thc_prev: Option<(Instant, [f64; 3])>,
    thc_speed: f64,
    /// A height-controlled cut is running now.
    thc_live: bool,
    /// Height map the cuts follow, and the plate Z it is measured from.
    zmap: Option<(mp_core::heightmap::HeightMap, f64)>,
    /// Z nudged by hand [mm], put on every move sent from now on.
    z_nudge: f64,
}

impl HwJob {
    /// Op index in `orig` of command `i` of the chunk.
    fn orig_of(&self, i: usize) -> Option<usize> {
        self.cmds.get(i).and_then(|c| self.map.get(c.1)).copied()
    }
}

/// Backlash test: back and forth between `a` and `b`.
struct Osc {
    axis: usize,
    a: [f64; 3],
    b: [f64; 3],
    to_b: bool,
    feed: f64,
    cycles: u32,
}

struct Worker {
    cfg: MachineConfig,
    shared: Arc<Mutex<MachineState>>,
    st: MachineState,
    rx: Receiver<Cmd>,
    repaint: Box<dyn Fn() + Send>,
    hw: Option<StockDriver<FtdiTransport>>,
    program: Option<Program>,
    target: Option<([f64; 3], f64)>,
    jog: Option<([f64; 3], f64)>,
    sim_speed: f64,
    paused: bool,
    hw_job: Option<HwJob>,
    last_steps_seen: [i32; 4],
    /// Step counters at the start of a jog and its direction (see tick_hw).
    jog_watch: Option<([i32; 4], [f64; 3])>,
    /// Motion commands that arrived while the controller was braking (it
    /// discards anything queued before braking ends).
    deferred: VecDeque<Cmd>,
    brake_still: u32,
    /// Waiting for the controller to come to rest after a stop/jog release.
    hw_braking: bool,
    /// Target of a go-to on the controller, checked once it has stopped.
    goto_check: Option<[f64; 3]>,
    /// A go-to (not a job) that lowers Z is running: material detect stops it.
    z_down_goto: bool,
    /// Ticks at rest with the braking flag still set after a stop.
    brake_stuck: u16,
    /// Next automatic connect attempt.
    retry_at: Option<Instant>,
    /// Controller restart handling: not again before this.
    restart_at: Option<Instant>,
    /// The user pressed Disconnect: no automatic reconnects.
    user_offline: bool,
    /// Continuous jog on the controller: (last queued point, far end, feed).
    /// Short pieces are kept ~0.4 s ahead while the key is held, so the
    /// machine stops within millimetres even if this program dies.
    /// Held jog on the controller (pieces streamed ahead, see `HwJog`).
    hw_jog: Option<HwJog>,
    /// Per axis: the way it was moving when one of its limit switches closed
    /// (+1 / −1, 0 = none closed or not known). Moves that way stay blocked
    /// until the switch opens, whichever end it is set up as.
    limit_dir: [i8; 3],
    /// Position at the last limit check (gives the way each axis moves).
    limit_prev_pos: [f64; 3],
    /// Speed readout on the controller: position and time it was last taken.
    feed_probe: Option<(Instant, [f64; 3])>,
    /// Next diagnostics (inputs/flags) poll.
    diag_at: Instant,
    /// Homing on the real controller (inputs polled every tick).
    hw_home: Option<Homing>,
    osc: Option<Osc>,
    /// When the air solenoid outputs go off.
    air_off_at: Option<Instant>,
    /// Inputs at the last diagnostics poll (edge detection); None until the
    /// first poll after connecting / a polarity change, which only records.
    last_inputs: Option<u8>,
    /// Outputs a "while held" input switched on (general inputs 1/2, then
    /// the expander inputs).
    held_output: [bool; 2 + EXP_MAX],
    /// ARC OK has been seen since the torch last fired (lost-arc watch).
    arc_seen: bool,
    /// Polls in a row with the torch on but no ARC OK.
    arc_low: u8,
    // ---- simulation of cutting with height control ----
    /// Uneven plate on.
    sim_plate: bool,
    /// Machine Z of the plate (work Z 0) of the running job.
    sim_work_z: f64,
    /// Height map jobs follow, and the one the running job follows with
    /// the plate Z its heights are measured from.
    zmap: Option<mp_core::heightmap::HeightMap>,
    /// The simulated sheet's shape (always there; Uneven plate adds hills).
    sim_sheet: crate::thc::SimSheet,
    run_map: Option<(mp_core::heightmap::HeightMap, f64)>,
    /// Height map probe run: its sensing (Some(true) = floating head) and
    /// the retries left for the touch now.
    map_sense: Option<mp_core::heightmap::MapSense>,
    /// Simulator: the held jog's velocity [mm/s] and distance so far.
    sim_jog: ([f64; 3], f64),
    map_retries: usize,
    /// Expander outputs a job or macro switched on (go off on STOP).
    exp_by_ops: u32,
    /// Marking outputs and expander outputs switched off by a pause, to
    /// switch on again on resume.
    paused_outs: (Vec<u8>, u32),
    /// The cutting move being simulated, and the speed now [mm/s].
    sim_cut: Option<SimCut>,
    sim_v: f64,
    /// Seconds (simulated) since the torch fired, and the simulation clock.
    sim_arc_t: f64,
    sim_clock: f64,
    /// THC target from the material preset (0 = auto) and the one in use.
    thc_preset_v: f64,
    thc_target: f64,
    /// Z correction made by THC in this cut [mm].
    thc_offset: f64,
    // ---- I/O expander ----
    exp: Expander,
    /// Manual expander outputs on (bit 0 = output 1).
    exp_manual: u32,
    /// "Job finished" outputs stay on until then.
    exp_finished_until: Option<Instant>,
    /// Expander inputs at the last tick (edge detection).
    exp_last_inputs: Option<u32>,
    /// Simulated job: waiting for an expander input (n, on, deadline, op).
    sim_exp_wait: Option<(u8, bool, Instant, usize)>,
    /// ARC auto restarts used in this job.
    restarts: Restarts,
    /// Contour the simulated job is on (its PathStart index).
    sim_path: usize,
    /// Input rules whose condition was true at the last tick (edges);
    /// `None` until the first look, so rules true at start-up stay quiet.
    rules_on: Option<Vec<bool>>,
    /// Since when each rule's condition has held (for "hold for").
    rule_since: Vec<Option<Instant>>,
    /// Rules are being checked for a job start / resume ("Job starting").
    rule_starting: bool,
    /// A job has just finished: "Job finished" holds for one rule check.
    rule_finished: bool,
    /// Jobs started since PlasmLogic connected ("First job since power on").
    jobs_started: u32,
    /// A RUN / STOP screen came up as the job started: pause it once running.
    pause_at_start: bool,
    /// Simulated homing: the axes it homes, marked homed when it ends.
    sim_home_axes: [bool; 3],
    /// Limit switches at the last check (`None` before the first look).
    limits_prev: Option<[bool; 6]>,
    measure: Option<Measure>,
    /// Position file, and what was last saved there (or loaded at start-up).
    pos_file: Option<std::path::PathBuf>,
    pos_saved: Option<SavedPos>,
    last_pos_saved: Option<[f64; 3]>,
    /// E-STOP was locked when the controller went.
    estop_kept: bool,
    last_pos_at: Instant,
    pos_save_at: Instant,
}

impl Worker {
    fn new(cfg: MachineConfig, shared: Arc<Mutex<MachineState>>, rx: Receiver<Cmd>, repaint: Box<dyn Fn() + Send>) -> Self {
        let vars = cfg.vars.iter().map(|v| v.start_on).collect();
        let mut w = Self {
            cfg,
            shared,
            st: MachineState::default(),
            rx,
            repaint,
            hw: None,
            program: None,
            target: None,
            jog: None,
            sim_speed: 1.0,
            paused: false,
            hw_job: None,
            last_steps_seen: [i32::MIN; 4],
            jog_watch: None,
            deferred: VecDeque::new(),
            brake_still: 0,
            hw_braking: false,
            goto_check: None,
            z_down_goto: false,
            brake_stuck: 0,
            retry_at: None,
            restart_at: None,
            // Development aid: stay in simulation even with a controller plugged in.
            user_offline: std::env::var_os("PLASMLOGIC_OFFLINE").is_some(),
            hw_jog: None,
            limit_dir: [0; 3],
            limit_prev_pos: [0.0; 3],
            feed_probe: None,
            diag_at: Instant::now(),
            hw_home: None,
            osc: None,
            air_off_at: None,
            last_inputs: None,
            held_output: [false; 2 + EXP_MAX],
            arc_seen: false,
            arc_low: 0,
            sim_plate: false,
            zmap: None,
            sim_sheet: Default::default(),
            run_map: None,
            map_sense: None,
            sim_jog: ([0.0; 3], 0.0),
            map_retries: 0,
            sim_work_z: 0.0,
            exp_by_ops: 0,
            paused_outs: (vec![], 0),
            sim_cut: None,
            sim_v: 0.0,
            sim_arc_t: 0.0,
            sim_clock: 0.0,
            thc_preset_v: 0.0,
            thc_target: 0.0,
            thc_offset: 0.0,
            exp: Expander::new(),
            exp_manual: 0,
            exp_finished_until: None,
            exp_last_inputs: None,
            sim_exp_wait: None,
            restarts: Restarts::default(),
            sim_path: 0,
            rules_on: None,
            rule_since: vec![],
            rule_starting: false,
            rule_finished: false,
            jobs_started: 0,
            pause_at_start: false,
            sim_home_axes: [false; 3],
            limits_prev: None,
            measure: None,
            pos_file: None,
            pos_saved: None,
            pos_save_at: Instant::now(),
            last_pos_saved: None,
            estop_kept: false,
            last_pos_at: Instant::now(),
        };
        w.st.vars = vars;
        // Simulation starts with Z at the top.
        w.st.pos[2] = w.st.pos[2].min(w.cfg.z.soft_max);
        w
    }

    fn log(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        log_line(&mut self.st.log, msg);
    }

    /// Keep the saved position up to date (on change, at most once a second).
    fn save_position(&mut self, steps: [i32; 4]) {
        let Some(d) = &self.hw else { return };
        // Mid-homing the origin is about to change.
        if self.hw_home.is_some() {
            return;
        }
        let p = SavedPos { origin: d.origin, steps, homed: self.st.homed_axes, z_from_switch: true };
        if self.pos_saved == Some(p) || self.pos_save_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.pos_saved = Some(p);
        self.pos_save_at = Instant::now();
        if let Some(f) = &self.pos_file {
            p.save(f);
        }
    }

    /// The controller went (power off, unplugged): an E-STOP lock from it
    /// doesn't hold up the simulation. It comes back on reconnecting.
    fn estop_to_sim(&mut self) {
        self.st.sim_inputs &= !(1 << IN_ESTOP);
        if self.st.estop {
            self.st.estop = false;
            self.estop_kept = true;
            self.log("E-STOP lock cleared for the simulation (it comes back when the controller reconnects)");
        }
    }

    /// Where the head was last (real or simulated), so the simulation starts
    /// there next time and not at 0,0.
    fn last_pos_file(&self) -> Option<std::path::PathBuf> {
        self.pos_file.as_ref().map(|f| f.with_file_name("last-position.toml"))
    }

    fn save_last_pos(&mut self) {
        if self.st.run != RunState::Idle || self.last_pos_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        let p = self.st.pos;
        if self.last_pos_saved.is_some_and(|q| (0..3).all(|i| (q[i] - p[i]).abs() < 0.01)) {
            return;
        }
        self.last_pos_saved = Some(p);
        self.last_pos_at = Instant::now();
        if let Some(f) = self.last_pos_file() {
            let _ = std::fs::write(f, format!("x = {:.3}\ny = {:.3}\nz = {:.3}\n", p[0], p[1], p[2]));
        }
    }

    /// Start the simulation where the head was last.
    fn load_last_pos(&mut self) {
        let Some(f) = self.last_pos_file() else { return };
        let Ok(s) = std::fs::read_to_string(f) else { return };
        let Ok(t) = s.parse::<toml::Table>() else { return };
        let get = |k: &str| t.get(k).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
        if let (Some(x), Some(y), Some(z)) = (get("x"), get("y"), get("z")) {
            let c = &self.cfg;
            let p = [x.clamp(c.x.soft_min.min(0.0), c.x.soft_max), y.clamp(c.y.soft_min.min(0.0), c.y.soft_max), z.min(c.z.soft_max)];
            self.st.pos = p;
            self.last_pos_saved = Some(p);
        }
    }

    fn publish(&mut self) {
        self.st.paused_cut = match (&self.hw_job, &self.program) {
            (Some(j), _) => j.paused && j.paused_at.is_some_and(|t| cutting_at(&j.orig, t)),
            (None, Some(p)) => self.paused && !p.homing && cutting_at(&p.ops, p.idx),
            _ => false,
        };
        *self.shared.lock().unwrap() = self.st.clone();
        (self.repaint)();
    }

    fn run(mut self) {
        self.log("Offline / simulation mode");
        watchdog::start();
        let mut last = Instant::now();
        let mut published = Instant::now();
        loop {
            watchdog::beat("tick");
            loop {
                match self.rx.try_recv() {
                    Ok(c) => {
                        let what = format!("{c:?}");
                        watchdog::beat(&what);
                        let t0 = Instant::now();
                        self.handle(c);
                        let took = t0.elapsed();
                        if took > Duration::from_millis(500) {
                            crate::crash::log_to_file(&format!("[slow] {:.1} s handling {}", took.as_secs_f64(), watchdog::short(&what)));
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            let now = Instant::now();
            let dt = (now - last).as_secs_f64().min(0.1);
            last = now;
            // Keep trying to reach the controller (e.g. once MyPlasmCNC.exe is
            // closed), but never switch over in the middle of a simulated job.
            if self.hw.is_none()
                && self.cfg.auto_connect
                && !self.user_offline
                && self.program.is_none()
                && self.st.run == RunState::Idle
                && self.retry_at.is_none_or(|t| now >= t)
            {
                self.retry_at = Some(now + Duration::from_secs(3));
                self.connect();
            }
            let t0 = Instant::now();
            watchdog::beat(if self.hw.is_some() { "tick_hw" } else { "tick_sim" });
            let busy = if self.hw.is_some() { self.tick_hw() } else { self.tick_sim(dt) };
            self.save_last_pos();
            if t0.elapsed() > Duration::from_millis(500) {
                crate::crash::log_to_file(&format!("[slow] {:.1} s in the controller tick (run {:?}, queue {})", t0.elapsed().as_secs_f64(), self.st.run, self.st.queue));
            }
            watchdog::beat("tick_air/exp/limits/rules");
            self.tick_air();
            self.tick_exp();
            self.tick_limits();
            self.tick_rules();
            // The worker ticks every 8 ms while busy; the screen only needs
            // ~30 updates a second (each one copies the state and redraws).
            if !busy || published.elapsed() >= Duration::from_millis(33) {
                published = Instant::now();
                self.publish();
            }
            std::thread::sleep(Duration::from_millis(if busy { 8 } else { 40 }));
        }
    }

    /// The controller lost power and came back while PlasmLogic stayed connected:
    /// everything it was doing is gone, its inputs aren't read until the
    /// parameter set is loaded again, and the step counters restarted.
    /// Connect again from scratch (as unplugging the USB did).
    /// Homing did not start: log it and show why.
    fn home_refused(&mut self, why: &str) {
        self.log(format!("Homing not started: {why}"));
        self.st.notice = ("Homing not started".into(), why.to_string());
        self.st.notice_seq += 1;
    }

    fn controller_restarted(&mut self) {
        let was_job = self.hw_job.is_some();
        self.hw = None;
        self.hw_job = None;
        self.hw_jog = None;
        self.hw_home = None;
        self.osc = None;
        self.jog = None;
        self.hw_braking = false;
        self.deferred.clear();
        self.st.diag = None;
        self.st.estop_input = false;
        self.st.probing = false;
        self.st.backlash = None;
        self.st.run = RunState::Idle;
        self.last_inputs = None;
        self.log("Controller restarted (power cut?) – connecting again");
        self.connect();
        let what = if was_job { "The job stopped where it was. " } else { "" };
        let unlock = if self.st.estop { "Press Unlock (release E-STOP first if it is pressed), then home. " } else { "Home the machine. " };
        self.st.notice = ("Controller restarted".into(), format!("The controller lost power and came back. {what}{unlock}Positions are kept only if they were saved."));
        self.st.notice_seq += 1;
    }

    fn connect(&mut self) {
        match FtdiTransport::open(DESCRIPTION).and_then(|t| {
            let mut d = StockDriver::new(t, self.cfg.clone());
            let fw = d.firmware_version()?;
            Ok((d, fw))
        }) {
            Ok((mut d, fw)) => {
                // Before our parameter set goes in: one still loaded means
                // the controller stayed on, so its step counters are good.
                let kept_power = d.diagnostics().is_ok_and(|g| g.params_loaded());
                let now = d.send(Command::Poll).map(|s| s.steps);
                // Our settings replace whatever parameter set MyPlasmCNC.exe
                // loaded (it survives until power-off).
                let loaded = d.load_params();
                // Without a saved position the origin is 0: positions are
                // relative to power-up until the machine is homed again.
                self.st.homed = false;
                self.st.homed_axes = [false; 3];
                let mut restored = None;
                if let (Some(p), Ok(now)) = (self.pos_saved, now) {
                    let (mut origin, mut homed, msg) = p.restore(now, kept_power);
                    let mut msg = msg.to_string();
                    if !p.z_from_switch {
                        // Saved before Z counted from its switch: Z reads 0
                        // here until it is homed.
                        origin[2] = now[2];
                        homed[2] = false;
                        msg.push_str(" Z now counts from its home switch: home Z.");
                    }
                    d.origin = origin;
                    let mm = d.kin().mm(now);
                    d.set_tracked_position(mm);
                    self.st.pos = mm;
                    self.st.homed_axes = homed;
                    self.st.homed = homed.iter().all(|&h| h);
                    restored = Some(format!("{msg} X {:.2} Y {:.2} Z {:.2}", mm[0], mm[1], mm[2]));
                }
                self.hw = Some(d);
                self.last_inputs = None;
                self.jobs_started = 0;
                self.st.link = Link::Connected { firmware: fw.clone() };
                self.log(format!("Connected to MyPlasm controller, firmware {fw}"));
                if std::mem::take(&mut self.estop_kept) {
                    // Locked when the controller went: locked again.
                    self.st.estop = true;
                    self.log("E-STOP was on when the controller went – press Unlock");
                }
                match loaded {
                    Ok(()) => self.log(format!(
                        "Loaded parameter set: RS485 interface {}, input polarity from Settings → I/O",
                        if self.cfg.thc.interface_enabled { "on" } else { "off" }
                    )),
                    Err(e) => self.log(format!("Loading the parameter set failed: {e}")),
                }
                if let Some(m) = restored {
                    self.log(m);
                }
                // Keep the Z count high: 0 at the lowest Z (after a power cut
                // it restarts near 0).
                self.renumber_z();
                if !self.cfg.allow_hw_motion {
                    self.log("Motion on the real controller is disabled (Settings → Software)");
                }
            }
            Err(e) => {
                let msg = e.to_string();
                // Retries run every few seconds: only log changes.
                if self.st.link != Link::Error(msg.clone()) {
                    self.log(format!("Connect failed: {msg} – simulation until it connects"));
                }
                self.st.link = Link::Error(msg);
            }
        }
    }

    /// Material detect input (ohmic / floating head) is closed now.
    fn material_closed(&self) -> bool {
        if self.hw.is_some() {
            self.st.diag.is_some_and(|g| g.params_loaded() && g.input(self.cfg.sensing.probe_input))
        } else {
            self.st.sim_inputs & (1 << crate::homing::IN_MATERIAL) != 0
        }
    }

    /// A jog or go-to (not a job, homing or probe) is lowering Z.
    fn z_down_moving(&self) -> bool {
        let jog = self.jog.is_some_and(|(d, _)| d[2] < 0.0);
        let moving = if self.hw.is_some() { self.st.run == RunState::Jogging } else { self.target.is_some() };
        let goto = self.z_down_goto && self.program.is_none() && self.hw_job.is_none() && moving;
        jog || goto
    }

    /// Material detect closed while Z was going down: stop there.
    fn stop_z_down(&mut self) {
        if self.jog.is_some_and(|(d, _)| d[2] < 0.0) {
            if self.hw.is_some() {
                // Only ~0.1 s is queued: let it run out (no 0xC8, which can
                // leave the controller braking with an empty queue).
                self.deferred.retain(|c| !matches!(c, Cmd::JogStart { .. }));
                self.jog = None;
                self.hw_jog = None;
                self.hw_braking = true;
                self.brake_still = 0;
            } else {
                self.handle(Cmd::JogStop);
            }
        }
        if self.z_down_goto {
            self.z_down_goto = false;
            self.goto_check = None;
            if let Some(d) = &mut self.hw {
                if let Err(e) = d.smooth_stop() {
                    log_line(&mut self.st.log, format!("Stop failed: {e}"));
                }
                self.hw_braking = true;
                self.brake_still = 0;
            } else {
                self.target = None;
                self.st.run = RunState::Idle;
            }
        }
        self.log("Material detect closed: Z stopped");
    }

    /// At rest: run the commands that waited for it, in order. Each runs
    /// once: one that starts moving again holds the rest back until the next
    /// rest (pressing a step jog several times while it moves). Popping
    /// until empty looped for ever then, as each was put straight back.
    fn run_deferred(&mut self) {
        let waiting: Vec<Cmd> = self.deferred.drain(..).collect();
        for c in waiting {
            self.handle(c);
        }
    }

    fn hw_motion_allowed(&mut self) -> bool {
        if self.hw.is_some() && !self.cfg.allow_hw_motion {
            self.log("Blocked: motion/outputs on the real controller are disabled in Settings → Software");
            return false;
        }
        if self.st.estop {
            self.log("Blocked: E-STOP – release it and press Unlock");
            return false;
        }
        true
    }

    /// Nothing is moving or running (jobs, jogs, homing, tests).
    fn idle(&self) -> bool {
        self.program.is_none()
            && self.hw_job.is_none()
            && self.hw_home.is_none()
            && self.osc.is_none()
            && self.jog.is_none()
            && self.target.is_none()
            && !self.hw_braking
    }

    /// Jogs and "go to" moves are limited to the safety speed of every
    /// moving axis that has not been homed yet (with homing switches).
    fn safe_feed(&self, moving: [bool; 3], feed: f64) -> f64 {
        let c = &self.cfg;
        if !(c.safe_speed_until_homed && c.home_switches) {
            return feed;
        }
        let axes = [&c.x, &c.y, &c.z];
        (0..3).filter(|&i| moving[i] && !self.st.homed_axes[i]).fold(feed, |f, i| f.min(axes[i].safe_speed.max(1.0)))
    }

    /// Shown state after switching output `n` (`TORCH`, 1 or 2) in the
    /// simulation or before the next poll.
    fn set_out_state(&mut self, n: u8, on: bool) {
        let rs485 = self.cfg.thc.torch_via_rs485();
        match n {
            TORCH => self.st.torch = on,
            1 => {
                self.st.out1 = on;
                if !rs485 {
                    self.st.torch = on;
                }
            }
            _ => self.st.out2 = on,
        }
    }

    /// Pause: the scriber / marker outputs and the expander outputs the
    /// job switched on go off (remembered for resume).
    fn pause_outputs(&mut self) {
        use mp_core::config::OutputMode;
        let mut outs = vec![];
        for (n, mode, on) in [(1u8, self.cfg.io.out1, self.st.out1), (2, self.cfg.io.out2, self.st.out2)] {
            if on && matches!(mode, OutputMode::Marker | OutputMode::Pen) {
                outs.push(n);
                if let Some(d) = &mut self.hw {
                    let _ = d.set_output_now(n, false);
                }
                self.set_out_state(n, false);
            }
        }
        let exp = self.exp_by_ops & self.exp_manual;
        self.exp_manual &= !exp;
        self.paused_outs = (outs, exp);
    }

    /// Start the air-off countdown if an air solenoid output is on.
    fn schedule_air_off(&mut self) {
        let air = self.cfg.io.air_outputs();
        if air.iter().any(|&n| if n == 1 { self.st.torch } else { self.st.out2 })
            || (self.hw.is_some() && !air.is_empty())
            || self.cfg.expander.has_air()
        {
            self.air_off_at = Some(Instant::now());
        }
    }

    fn tick_air(&mut self) {
        let Some(t) = self.air_off_at else {
            self.st.air_off_in = None;
            return;
        };
        let now = Instant::now();
        if now < t {
            self.st.air_off_in = Some((t - now).as_secs_f64());
            return;
        }
        self.air_off_at = None;
        self.st.air_off_in = None;
        for n in self.cfg.io.air_outputs() {
            if let Some(d) = &mut self.hw {
                let _ = d.set_output_now(n, false);
            }
            self.set_out_state(n, false);
        }
        self.log("Air off");
    }

    /// Name of the first expander input set to "Required" that is off.
    fn missing_required(&self) -> Option<String> {
        let e = &self.cfg.expander;
        if !e.enabled {
            return None;
        }
        e.inputs
            .iter()
            .enumerate()
            .take(EXP_MAX)
            .find(|(i, inp)| inp.mode == ExpInMode::Required && !self.st.exp.input(*i as u8 + 1))
            .map(|(i, _)| e.in_name(i as u8 + 1))
    }

    /// Is this input on (NC already applied)? `None` while it can't be read
    /// yet (controller inputs before the first poll, expander not found).
    fn input_on(&self, src: InSrc) -> Option<bool> {
        match src {
            InSrc::Controller(i) => {
                if self.hw.is_some() {
                    self.st.diag.filter(|g| g.params_loaded()).map(|g| g.input(i as usize))
                } else {
                    Some(self.st.sim_inputs & (1u8.checked_shl(i as u32).unwrap_or(0)) != 0)
                }
            }
            InSrc::Expander(n) => {
                // The simulated expander always "reads"; a real one only once found.
                if !self.cfg.expander.enabled {
                    None
                } else {
                    Some(self.st.exp.input(n))
                }
            }
            InSrc::Var(n) => Some(self.st.vars.get(n as usize).copied().unwrap_or(false)),
        }
    }

    /// Your own switches follow the settings (new ones start as set there).
    fn fit_vars(&mut self, cfg: &MachineConfig) {
        let v = &mut self.st.vars;
        v.truncate(cfg.vars.len());
        for k in v.len()..cfg.vars.len() {
            v.push(cfg.vars[k].start_on);
        }
    }

    /// Ask the GUI to show warning screen `i`. A RUN / STOP screen pauses a
    /// running job (or the job just being started) until it is answered.
    fn show_warning(&mut self, i: usize) {
        self.show_warning_at(i, false);
    }

    /// `show_warning`; `starting`: as a job starts / resumes (the rules of that moment).
    fn show_warning_at(&mut self, i: usize, starting: bool) {
        let w = self.cfg.warnings.get(i).cloned();
        if let Some(w) = &w {
            if w.buttons == mp_core::config::WarnButtons::RunStop {
                if starting {
                    self.pause_at_start = true;
                } else if matches!(self.st.run, RunState::Running) && (self.program.as_ref().is_some_and(|p| !p.homing) || self.hw_job.is_some()) {
                    self.handle(Cmd::Pause);
                }
            }
        }
        let title = w.map(|w| w.title);
        match title {
            Some(t) => {
                self.st.warn_idx = i;
                self.st.warn_seq += 1;
                self.log(format!("Warning: {t}"));
            }
            None => self.log(format!("Warning screen {} does not exist (Settings → Logic)", i + 1)),
        }
    }

    /// Is the machine in this state now (logic rules)?
    fn mach_state(&self, s: MachState) -> bool {
        let job = self.program.as_ref().is_some_and(|p| !p.homing) || self.hw_job.is_some();
        let run = self.st.run;
        match s {
            MachState::Idle => run == RunState::Idle && !job,
            MachState::Moving => matches!(run, RunState::Jogging | RunState::Running | RunState::Homing),
            MachState::Jogging => run == RunState::Jogging,
            MachState::Homing => run == RunState::Homing,
            MachState::Probing => self.st.probing,
            MachState::Running => job && run == RunState::Running,
            MachState::Cutting => self.st.torch,
            MachState::Paused => run == RunState::Paused,
            MachState::Starting => self.rule_starting,
            MachState::Finished => self.rule_finished,
            MachState::EStop => self.st.estop,
            MachState::Homed => self.st.homed,
            MachState::MacroRunning => {
                let not_job = |l: &str| !l.starts_with("Job");
                self.program.as_ref().is_some_and(|p| !p.homing && not_job(&p.label)) || self.hw_job.as_ref().is_some_and(|j| not_job(&j.label))
            }
            MachState::FirstJob => self.jobs_started == 0,
            MachState::LimitClosed => self.st.limits.iter().any(|&l| l),
            MachState::Connected => self.hw.is_some(),
        }
    }

    /// OUT1 / OUT2, or expander output n, is on now.
    fn output_on(&self, exp: bool, n: u8) -> bool {
        if exp {
            (1..=32).contains(&n) && self.st.exp.outputs & (1 << (n - 1)) != 0
        } else if n == 1 {
            self.st.out1
        } else {
            self.st.out2
        }
    }

    /// Every logic rule (layers flattened) and whether it holds now.
    fn rules_now(&self) -> Vec<RuleNow> {
        eval_rules(&self.cfg.rules, &|c: &Cond| match c {
            Cond::Input { src, on } => self.input_on(*src).map(|v| v == *on),
            Cond::State { state, is } => Some(self.mach_state(*state) == *is),
            Cond::Var { n, on } => self.st.vars.get(*n).map(|v| v == on),
            Cond::Output { exp, n, on } => Some(self.output_on(*exp, *n) == *on),
            Cond::Group { .. } => None,
        })
    }

    /// Carry out the actions of a rule that has just come true.
    /// `BlockStart` is a lasting condition, checked at start / resume.
    fn rule_fire(&mut self, r: &RuleNow, starting: bool) {
        let what = format!("rule \"{}\"", r.name);
        for a in &r.actions {
            match *a {
                RuleAction::BlockStart => {}
                RuleAction::Pause => {
                    if !starting && self.mach_state(MachState::Running) {
                        self.log(format!("Pausing: {what}"));
                        self.handle(Cmd::Pause);
                    }
                }
                RuleAction::Stop => {
                    if !starting && self.st.run != RunState::Idle {
                        self.log(format!("Stopping: {what}"));
                        self.handle(Cmd::Stop);
                    }
                }
                RuleAction::Warn(w) => self.show_warning_at(w, starting),
                RuleAction::SetVar { n, on } => {
                    if let Some(v) = self.st.vars.get_mut(n) {
                        if *v != on {
                            *v = on;
                            let name = self.cfg.vars.get(n).map_or(String::new(), |v| v.name.clone());
                            self.log(format!("{what}: {name} {}", if on { "ON" } else { "OFF" }));
                        }
                    }
                }
                RuleAction::Output { n, on } => self.handle(Cmd::Output { n, on }),
                RuleAction::ExpOutput { n, on } => self.handle(Cmd::ExpOutput { n, on }),
                RuleAction::Macro(i) => {
                    // The GUI runs it (if the machine is free then).
                    if self.st.run == RunState::Idle && !starting {
                        self.log(format!("{what}: running macro {}", i + 1));
                        self.st.input_action = InputMode::Macro(i);
                        self.st.input_seq += 1;
                    }
                }
            }
        }
    }

    /// Refuse to start (or resume) a torch job while a rule with "Don't
    /// start" holds (with the "Job starting" state true). Rules that come
    /// true because the job starts do their other actions.
    fn blocked_by_rule(&mut self, what: &str) -> bool {
        self.rule_starting = true;
        let now = self.rules_now();
        self.rule_starting = false;
        let blocking: Vec<RuleNow> = now.iter().filter(|r| r.active && r.actions.contains(&RuleAction::BlockStart)).cloned().collect();
        if !blocking.is_empty() {
            for r in &blocking {
                self.log(format!("Not {what}: rule \"{}\"", r.name));
                for a in &r.actions {
                    if let RuleAction::Warn(w) = *a {
                        self.show_warning(w);
                    }
                }
            }
            return true;
        }
        if let Some(before) = self.rules_on.clone().filter(|b| b.len() == now.len()) {
            for (r, was) in now.iter().zip(before) {
                if r.active && !was {
                    self.rule_fire(r, true);
                }
            }
        }
        false
    }

    /// Logic rules: when a rule comes true (and every rule it sits in is
    /// true), carry out its actions once.
    fn tick_rules(&mut self) {
        let now = self.rules_now();
        self.rule_finished = false;
        // "Hold for": a rule counts once its condition has held that long.
        let t = Instant::now();
        if self.rule_since.len() != now.len() {
            self.rule_since = vec![None; now.len()];
        }
        let on: Vec<bool> = now
            .iter()
            .zip(self.rule_since.iter_mut())
            .map(|(r, since)| {
                if !r.active {
                    *since = None;
                    return false;
                }
                let s = *since.get_or_insert(t);
                r.hold_ms == 0 || t.duration_since(s) >= Duration::from_millis(r.hold_ms as u64)
            })
            .collect();
        self.st.rules_active = on.clone();
        let before = match self.rules_on.take() {
            Some(b) if b.len() == on.len() => b,
            _ => {
                // First look (or the rules changed): quiet.
                self.rules_on = Some(on);
                return;
            }
        };
        self.rules_on = Some(on.clone());
        for ((r, is), was) in now.iter().zip(on).zip(before) {
            if is && !was {
                self.rule_fire(r, false);
            }
        }
    }

    /// Limit switch end `k` is closed (any of its inputs; the simulator has
    /// switches 5 mm past the soft limits).
    fn limit_closed(&self, k: usize) -> bool {
        let inputs = self.cfg.limit_inputs(k);
        if inputs.is_empty() {
            return false;
        }
        let by_input = inputs.into_iter().any(|s| self.input_on(s) == Some(true));
        let sim = self.hw.is_none() && {
            let (axis, sign) = LimitsConfig::end_axis(k);
            let a = [&self.cfg.x, &self.cfg.y][axis];
            let p = self.st.pos[axis];
            if sign < 0.0 { p <= a.soft_min - SIM_LIMIT_OVER } else { p >= a.soft_max + SIM_LIMIT_OVER }
        };
        by_input || sim
    }

    /// Which closed ends hold back moves. One switch input wired for both
    /// ends of an axis closes both: once the axis is homed, the position
    /// tells which end it is (the half of the travel it is in), so moves
    /// away from it are let through; not homed, PlasmLogic can't tell which end it
    /// is, and lets moves either way through (jog away carefully).
    fn limit_block_ends(&self, raw: [bool; 6]) -> [bool; 6] {
        let mut out = raw;
        for lo in [0usize, 2, 4] {
            let hi = lo + 1;
            if !(raw[lo] && raw[hi]) {
                continue;
            }
            let a = self.cfg.limit_inputs(lo);
            let b = self.cfg.limit_inputs(hi);
            let shared = a.iter().any(|s| b.contains(s) && self.input_on(*s) == Some(true));
            if !shared {
                continue;
            }
            let (axis, _) = LimitsConfig::end_axis(lo);
            if self.limit_dir[axis] != 0 {
                // It closed while moving that way: that end.
                out[lo] = self.limit_dir[axis] < 0;
                out[hi] = self.limit_dir[axis] > 0;
            } else if self.st.homed_axes[axis] {
                let c = [&self.cfg.x, &self.cfg.y][axis];
                let low_half = self.st.pos[axis] < (c.soft_min + c.soft_max) / 2.0;
                out[lo] = low_half;
                out[hi] = !low_half;
            } else {
                out[lo] = false;
                out[hi] = false;
            }
        }
        out
    }

    /// A closed limit switch that a move in direction `d` would drive further onto.
    fn limit_blocks(&self, d: [f64; 3]) -> Option<&'static str> {
        let block = self.limit_block_ends(self.st.limits);
        (0..6)
            .find(|&k| {
                let (axis, sign) = LimitsConfig::end_axis(k);
                block[k] && d[axis] * sign > 1e-9
            })
            .map(|k| LIMIT_ENDS[k])
            // A switch that closed while going this way, whatever end it is
            // set up as: not further onto it.
            .or_else(|| {
                (0..2).find(|&a| self.limit_dir[a] != 0 && d[a] * self.limit_dir[a] as f64 > 1e-9).map(|a| {
                    let k = a * 2 + (self.limit_dir[a] > 0) as usize;
                    LIMIT_ENDS[k]
                })
            })
    }

    /// Limit switches: one closing stops everything (outside homing and
    /// "Measure the travel"); moves further onto a closed one are refused.
    fn tick_limits(&mut self) {
        let now: [bool; 6] = std::array::from_fn(|k| self.limit_closed(k));
        self.st.limits = now;
        let before = self.limits_prev.replace(now);
        // Which way each axis is going (the jog, else how it moved since the
        // last check).
        let mut way = [0i8; 3];
        for a in 0..2 {
            let jd = self.jog.map_or(0.0, |(d, _)| d[a]);
            let dp = self.st.pos[a] - self.limit_prev_pos[a];
            way[a] = if jd.abs() > 1e-9 { jd.signum() as i8 } else if dp.abs() > 0.01 { dp.signum() as i8 } else { 0 };
        }
        self.limit_prev_pos = self.st.pos;
        self.st.braking = self.hw_braking;
        self.st.deferred = self.deferred.len();
        for a in 0..2 {
            let ends: Vec<usize> = (0..6).filter(|&k| LimitsConfig::end_axis(k).0 == a).collect();
            if !ends.iter().any(|&k| now[k]) {
                self.limit_dir[a] = 0;
            } else if ends.iter().any(|&k| now[k] && !before.is_some_and(|b| b[k])) && way[a] != 0 {
                self.limit_dir[a] = way[a];
            }
        }
        let homing = self.hw_home.is_some() || self.program.as_ref().is_some_and(|p| p.homing);
        if let Some(before) = before {
            for k in 0..6 {
                if now[k] && !before[k] && self.measure.is_none() && !homing {
                    // One input on both ends closes both: report it once.
                    if k % 2 == 1 && now[k - 1] && !before[k - 1] {
                        continue;
                    }
                    if self.st.run != RunState::Idle || !self.idle() {
                        self.handle(Cmd::Stop);
                        self.log(format!("Limit {} switch hit: stopped. Jog off it.", LIMIT_ENDS[k]));
                    } else {
                        self.log(format!("Limit {} switch closed", LIMIT_ENDS[k]));
                    }
                }
            }
        }
        self.st.limit_dir = self.limit_dir;
        self.tick_measure(now);
    }

    fn measure_abort(&mut self, why: String) {
        self.measure = None;
        self.st.measuring = false;
        self.st.measure_end = None;
        self.st.measure_err = why.clone();
        self.st.travel_seq += 1;
        self.handle(Cmd::JogStop);
        self.log(format!("Find max bed size: {why}"));
    }

    /// Speed towards the switches: the axis's homing speed.
    fn measure_feed(&self, axis: usize) -> f64 {
        [&self.cfg.x, &self.cfg.y][axis].homing_speed.max(10.0)
    }

    /// "Measure the travel": seek each limit switch slowly, note where it
    /// closes, back off, go on to the next.
    fn tick_measure(&mut self, now: [bool; 6]) {
        let Some(mut m) = self.measure.take() else { return };
        let still = self.st.run == RunState::Idle && !self.hw_braking;
        // Same back-off as homing: the bed found keeps it inside each switch.
        let backoff = self.cfg.homing.backoff.max(0.5);
        match m.end {
            None => {
                if !still {
                    self.measure = Some(m);
                    return;
                }
                let Some(k) = m.todo.pop_front() else {
                    // Done: the travel between each axis's switches.
                    let both = |a: usize| m.found[a].zip(m.found[a + 1]);
                    self.st.travel = [both(0), both(2)];
                    self.st.measure_err.clear();
                    self.st.measure_end = None;
                    self.st.travel_seq += 1;
                    self.st.measuring = false;
                    let fmt = |n: &str, t: Option<(f64, f64)>| match t {
                        Some((a, b)) => format!("{n} {a:.1} … {b:.1} ({:.1} mm)", b - a),
                        None => format!("{n} not measured"),
                    };
                    self.log(format!("Travel between the limit switches: {}, {}", fmt("X", self.st.travel[0]), fmt("Y", self.st.travel[1])));
                    return;
                };
                let (axis, sign) = LimitsConfig::end_axis(k);
                m.end = Some(k);
                m.tries = 0;
                m.from = self.st.pos[axis];
                self.st.measure_end = Some(k);
                self.log(format!("Find max bed size: driving to the {} switch", LIMIT_ENDS[k]));
                if now[k] || (k >= 2 && now[k + 2]) {
                    // Already on it.
                    m.found[k] = Some(self.st.pos[axis]);
                    self.st.measure_found = m.found;
                    m.backing = true;
                } else {
                    let mut dir = [0.0; 3];
                    dir[axis] = sign;
                    m.backing = false;
                    self.measure = Some(m);
                    let feed = self.measure_feed(axis);
                    self.handle(Cmd::JogStart { dir, feed });
                    if self.jog.is_none() {
                        self.measure_abort(format!("could not move towards the {} switch", LIMIT_ENDS[k]));
                    }
                    return;
                }
            }
            Some(k) if !m.backing => {
                let (axis, _) = LimitsConfig::end_axis(k);
                // On Y the second motor's switch counts too.
                let hit = now[k] || (k >= 2 && now[k + 2]);
                if hit {
                    m.found[k] = Some(self.st.pos[axis]);
                    self.st.measure_found = m.found;
                    m.backing = true;
                    self.log(format!("Find max bed size: {} switch at {:.1} mm", LIMIT_ENDS[k], self.st.pos[axis]));
                    self.measure = Some(m);
                    self.handle(Cmd::JogStop);
                    return;
                }
                if self.jog.is_none() && still {
                    self.measure = Some(m);
                    self.measure_abort(format!("stopped before reaching the {} switch (is it wired and set in Settings → Limits?)", LIMIT_ENDS[k]));
                    return;
                }
                if (self.st.pos[axis] - m.from).abs() > 6000.0 {
                    self.measure = Some(m);
                    self.measure_abort(format!("6 m and no {} switch – stopped", LIMIT_ENDS[k]));
                    return;
                }
            }
            Some(k) => {
                // Backing off: once still, move away, then on to the next end.
                if still {
                    let (axis, sign) = LimitsConfig::end_axis(k);
                    let on = now[k] || (k >= 2 && now[k + 2]);
                    // Still closed after backing off: a bit further each time.
                    let away = m.found[k].unwrap_or(self.st.pos[axis]) - sign * backoff * (1.0 + m.tries as f64);
                    if on || (self.st.pos[axis] - away).abs() > 0.05 {
                        if on && (self.st.pos[axis] - away).abs() <= 0.05 {
                            m.tries += 1;
                            // A switch may need a good way to open again: up to ~25 mm.
                            if m.tries as f64 * backoff > 25.0 {
                                self.measure = Some(m);
                                self.measure_abort(format!("the {} switch stays closed after backing off – check it", LIMIT_ENDS[k]));
                                return;
                            }
                            self.measure = Some(m);
                            return;
                        }
                        let mut t = [None; 3];
                        t[axis] = Some(away);
                        let feed = self.measure_feed(axis);
                        self.measure = Some(m);
                        self.handle(Cmd::MoveTo { target: t, feed });
                        if self.st.run == RunState::Idle && !self.hw_braking && (self.st.pos[axis] - away).abs() > 0.05 {
                            self.measure_abort(format!("could not back off the {} switch", LIMIT_ENDS[k]));
                        }
                        return;
                    }
                    m.end = None;
                }
            }
        }
        self.measure = Some(m);
    }

    /// Expander outputs that should be on now.
    fn exp_want(&self) -> u32 {
        let st = &self.st;
        let job = self.program.as_ref().is_some_and(|p| !p.homing) || self.hw_job.is_some();
        let finished = self.exp_finished_until.is_some_and(|t| Instant::now() < t);
        let mut want = 0u32;
        for (i, o) in self.cfg.expander.outputs.iter().enumerate().take(EXP_MAX) {
            let on = match o.mode {
                ExpOutMode::Manual => self.exp_manual & (1 << i) != 0,
                ExpOutMode::Running => st.run == RunState::Running,
                ExpOutMode::Paused => st.run == RunState::Paused,
                ExpOutMode::Idle => !matches!(st.run, RunState::Running | RunState::Paused | RunState::Homing),
                ExpOutMode::EStop => st.estop,
                ExpOutMode::Moving => st.run != RunState::Idle,
                ExpOutMode::Homing => st.run == RunState::Homing,
                ExpOutMode::Torch => st.torch,
                ExpOutMode::Air => job || self.air_off_at.is_some(),
                ExpOutMode::Finished => finished,
            };
            if on {
                want |= 1 << i;
            }
        }
        want
    }

    /// Debug: let go of every forced input and output.
    fn release_forced(&mut self) {
        if self.st.forced_in != 0 || self.st.exp_forced != [0; 3] {
            self.st.forced_in = 0;
            self.st.exp_forced = [0; 3];
            self.log("Debug: forced inputs and outputs released");
        }
    }

    /// Talk to the expander and act on its inputs (every worker tick).
    fn tick_exp(&mut self) {
        if !self.cfg.expander.enabled {
            if self.st.exp.link != crate::expander::ExpLink::Off {
                let log = self.exp.tick(&self.cfg.expander, 0, 0);
                for l in log {
                    self.log(l);
                }
                self.st.exp = self.exp.view.clone();
            }
            self.exp_last_inputs = None;
            return;
        }
        let want = (self.exp_want() | self.st.exp_forced[0]) & !self.st.exp_forced[1];
        // Status light on the board: 0 idle, 1 running, 2 paused, 3 E-STOP.
        let mode = if self.st.estop { 3 } else { match self.st.run { RunState::Running | RunState::Homing => 1, RunState::Paused => 2, _ => 0 } };
        let log = self.exp.tick(&self.cfg.expander, want, mode);
        for l in log {
            self.log(l);
        }
        self.st.exp = self.exp.view.clone();
        self.st.exp.inputs |= self.st.exp_forced[2];
        // Needed for jobs and lost while cutting: pause.
        let exp_ok = matches!(self.exp.view.link, ExpLink::Connected { .. } | ExpLink::Simulated);
        let cutting = self.st.run == RunState::Running && (self.hw_job.as_ref().is_some_and(|j| j.label.starts_with("Job")) || self.program.as_ref().is_some_and(|p| !p.homing && p.label.starts_with("Job")));
        if self.cfg.expander.required && !exp_ok && cutting {
            self.log("Expander lost – job paused");
            self.handle(Cmd::Pause);
            self.st.notice = ("Expander lost".into(), "The expander stopped answering, so the job paused. Check its USB cable, then Resume.".into());
            self.st.notice_seq += 1;
        }
        let now = self.st.exp.inputs;
        // The first reading after (re)connecting is the starting state.
        let Some(was) = self.exp_last_inputs.replace(now) else { return };
        if now == was {
            return;
        }
        // Rules first, before the inputs' own actions (see check_inputs).
        self.tick_rules();
        let job_running = self.hw_job.as_ref().is_some_and(|j| !j.pausing && !j.paused)
            || (self.program.as_ref().is_some_and(|p| !p.homing) && !self.paused);
        let inputs = self.cfg.expander.inputs.clone();
        for (i, inp) in inputs.iter().enumerate().take(EXP_MAX) {
            let bit = 1u32 << i;
            if (now ^ was) & bit == 0 {
                continue;
            }
            let on = now & bit != 0;
            match inp.mode {
                ExpInMode::Show => {}
                ExpInMode::Required => {
                    let name = self.cfg.expander.in_name(i as u8 + 1);
                    if !on && job_running {
                        self.handle(Cmd::Pause);
                        self.log(format!("{name} went off: job paused – fix it, then Resume"));
                    } else if !on {
                        self.log(format!("{name} is off: jobs will not start"));
                    } else {
                        self.log(format!("{name} is on again"));
                    }
                }
                ExpInMode::Action(m) => self.input_action(m, on, 2 + i),
            }
        }
    }

    fn handle(&mut self, c: Cmd) {
        if std::env::var_os("PLASMLOGIC_TRACE").is_some() {
            if !matches!(c, Cmd::SetConfig(_) | Cmd::Run { .. }) {
                eprintln!("{:?} cmd {:?} pos {:?} link {:?} run {:?}", Instant::now(), c, self.st.pos, self.st.link, self.st.run);
            }
        }
        if self.hw_braking && matches!(c, Cmd::JogStart { .. } | Cmd::MoveTo { .. } | Cmd::Run { .. } | Cmd::Home(_) | Cmd::Backlash { .. }) {
            if matches!(c, Cmd::JogStart { .. }) {
                // Only the latest held direction counts.
                self.deferred.retain(|c| !matches!(c, Cmd::JogStart { .. }));
            }
            self.deferred.push_back(c);
            return;
        }
        match c {
            Cmd::Connect => {
                self.user_offline = false;
                self.connect();
            }
            Cmd::Disconnect => {
                self.user_offline = true;
                self.hw = None;
                self.st.diag = None;
                self.st.estop_input = false;
                self.st.link = Link::Offline;
                self.log("Disconnected – simulation mode");
                self.estop_to_sim();
            }
            Cmd::SetConfig(cfg) => {
                self.fit_vars(&cfg);
                let reload = cfg.thc.interface_enabled != self.cfg.thc.interface_enabled
                    || cfg.io.inputs_nc != self.cfg.io.inputs_nc
                    || cfg.z.invert_dir != self.cfg.z.invert_dir
                    || cfg.sensing.ohmic != self.cfg.sensing.ohmic
                    || cfg.height_map.sense != self.cfg.height_map.sense;
                let new_floor = (cfg.z.soft_min - self.cfg.z.soft_min).abs() > 1e-9;
                let rescale = cfg.thc.arc_scale_factor() != self.cfg.thc.arc_scale_factor();
                self.cfg = *cfg;
                if let Some(d) = &mut self.hw {
                    d.cfg = self.cfg.clone();
                    if reload {
                        self.last_inputs = None;
                        if let Err(e) = d.load_params() {
                            self.log(format!("Loading the parameter set failed: {e}"));
                        }
                    } else if rescale {
                        if let Err(e) = d.load_arc_scale() {
                            self.log(format!("Setting the arc-voltage scale failed: {e}"));
                        }
                    }
                }
                if new_floor && self.st.run == RunState::Idle {
                    self.renumber_z();
                }
            }
            Cmd::SimSpeed(s) => self.sim_speed = s.clamp(0.1, 100.0),
            Cmd::SetVar { n, on } => {
                if let Some(v) = self.st.vars.get_mut(n) {
                    *v = on;
                }
            }
            Cmd::ThcTarget(v) => {
                let v = v.max(0.0);
                let changed = (v - self.thc_preset_v).abs() > 1e-9;
                self.thc_preset_v = v;
                // Changed while cutting: use it now, not only from the next cut.
                if changed && self.st.torch && self.st.run == RunState::Running {
                    self.thc_target = v;
                    if v <= 0.0 {
                        // Take it from the arc again once it has settled.
                        self.sim_arc_t = 0.0;
                        if let Some(j) = &mut self.hw_job {
                            j.thc_since = Some(Instant::now());
                        }
                        self.log("THC: taking the target from the arc once it settles");
                    } else {
                        self.log(format!("THC target now {v:.0} V"));
                    }
                }
            }
            Cmd::SimPlate(on) => self.sim_plate = on,
            Cmd::SimInput { n, on } => {
                if self.hw.is_some() || n > 7 {
                    return;
                }
                let was = self.st.sim_inputs;
                let now = if on { was | 1 << n } else { was & !(1 << n) };
                self.st.sim_inputs = now;
                self.last_inputs = Some(was);
                // The same safety and input handling as the controller's inputs.
                self.check_inputs(Diag { arc_raw: 0, aux_raw: 9999, flags: now as u32 | 0x10_0000 });
                // Debug: opening the simulated E-STOP also unlocks.
                if n == IN_ESTOP && !on && self.st.estop {
                    self.st.estop = false;
                    self.log("Simulation: E-STOP released and unlocked");
                }
            }
            Cmd::ExpOutput { n, on } => {
                if (1..=32).contains(&n) {
                    let bit = 1u32 << (n - 1);
                    self.exp_manual = if on { self.exp_manual | bit } else { self.exp_manual & !bit };
                }
            }
            Cmd::SimArcLoss => {
                let cutting = self.hw.is_none()
                    && !self.paused
                    && self.st.torch
                    && self.program.as_ref().is_some_and(|p| !p.homing && matches!(p.ops.get(p.idx.wrapping_sub(1)), Some(Op::Cut { .. })));
                if cutting {
                    self.log("Simulation: the arc went out");
                    self.arc_lost();
                } else if self.hw.is_none() && self.program.is_none() && self.st.torch {
                    self.handle(Cmd::Output { n: TORCH, on: false });
                    self.log("Simulation: the arc went out – torch switched off");
                } else {
                    self.log("Simulated arc loss: only while the torch is cutting");
                }
            }
            Cmd::ForceInput { n, on } => {
                if n > 7 {
                    return;
                }
                if self.hw.is_none() {
                    return self.handle(Cmd::SimInput { n, on });
                }
                self.st.forced_in = if on { self.st.forced_in | 1 << n } else { self.st.forced_in & !(1 << n) };
                self.log(format!("Debug: input {} {}", n + 1, if on { "forced closed" } else { "released" }));
                self.diag_at = Instant::now();
            }
            Cmd::ForceExpOutput { n, to } => {
                if (1..=32).contains(&n) {
                    let bit = 1u32 << (n - 1);
                    let f = &mut self.st.exp_forced;
                    f[0] &= !bit;
                    f[1] &= !bit;
                    match to {
                        Some(true) => f[0] |= bit,
                        Some(false) => f[1] |= bit,
                        None => {}
                    }
                    self.tick_exp();
                }
            }
            Cmd::ForceExpInput { n, on } => {
                if (1..=32).contains(&n) {
                    let bit = 1u32 << (n - 1);
                    let f = &mut self.st.exp_forced[2];
                    *f = if on { *f | bit } else { *f & !bit };
                    self.tick_exp();
                }
            }
            Cmd::ReleaseForced => self.release_forced(),
            Cmd::HeightMap(m) => self.zmap = m,
            Cmd::ZNudge(dz) => {
                let running = self.hw_job.as_ref().is_some_and(|j| !j.pausing && !j.paused) || (self.program.as_ref().is_some_and(|p| !p.homing) && !self.paused);
                if !running {
                    return;
                }
                self.st.z_nudge += dz;
                if let Some(j) = &mut self.hw_job {
                    j.z_nudge = self.st.z_nudge;
                } else {
                    // Simulator: at once.
                    self.st.pos[2] = (self.st.pos[2] + dz).clamp(self.cfg.z.soft_min, self.cfg.z.soft_max);
                    if let Some((t, _)) = &mut self.target {
                        t[2] = (t[2] + dz).clamp(self.cfg.z.soft_min, self.cfg.z.soft_max);
                    }
                }
                self.log(format!("Z nudged {dz:+.2} mm (now {:+.2} mm)", self.st.z_nudge));
            }
            Cmd::ExpanderPort { enabled, port, baud } => {
                let e = &mut self.cfg.expander;
                (e.enabled, e.port, e.baud) = (enabled, port, baud);
                self.tick_exp();
            }
            Cmd::SimExpInput { n, on } => {
                if (1..=32).contains(&n) {
                    let bit = 1u32 << (n - 1);
                    self.exp.sim_raw = if on { self.exp.sim_raw | bit } else { self.exp.sim_raw & !bit };
                    self.tick_exp();
                }
            }
            Cmd::JogStart { dir, feed } => {
                self.goto_check = None;
                if self.program.is_some() || self.hw_job.is_some() || self.hw_home.is_some() || self.osc.is_some() || !self.hw_motion_allowed() {
                    return;
                }
                if dir[2] < 0.0 && self.material_closed() {
                    self.log("Material detect is closed: Z can't go lower (jog Z up to clear it)");
                    return;
                }
                if let Some(end) = self.limit_blocks(dir) {
                    self.log(format!("Limit {end} switch is closed: jog the other way, off it"));
                    return;
                }
                let feed = self.safe_feed([dir[0] != 0.0, dir[1] != 0.0, dir[2] != 0.0], feed);
                // Already jogging (a second key for a diagonal, one let go, the
                // stick moved): just a new aim. The pieces streamed from here
                // on bend the velocity toward it at the axes' acceleration, so
                // an axis joining or leaving ramps instead of stopping.
                let steering = self.jog.is_some() && (self.hw.is_none() || self.hw_jog.is_some());
                self.target = None;
                self.st.run = RunState::Jogging;
                if steering {
                    if self.jog.is_some_and(|(d, _)| d != dir) {
                        self.jog_watch = None;
                    }
                    self.jog = Some((dir, feed));
                    return;
                }
                self.jog = Some((dir, feed));
                self.sim_jog = ([0.0; 3], 0.0);
                if self.hw.is_some() {
                    // Short pieces, ~0.15 s ahead, topped up in tick_hw while
                    // held; JogStop brakes and drops the rest.
                    let pos = self.st.pos;
                    let (lo, hi) = jog_bounds(&self.cfg, self.st.homed_axes, self.measure.is_some());
                    if self.last_steps_seen[0] != i32::MIN {
                        self.jog_watch = Some((self.last_steps_seen, dir));
                    }
                    let d = self.hw.as_mut().unwrap();
                    d.set_tracked_position(pos);
                    let mut j = HwJog { next: pos, v: [0.0; 3], dist: 0.0 };
                    let want = jog_want(dir, feed);
                    let r = d.send(Command::Resume).map_err(|e| e.to_string()).and_then(|_| jog_fill(d, &self.cfg, &mut j, want, lo, hi, 2, 0));
                    match r {
                        Ok(()) => self.hw_jog = Some(j),
                        Err(e) => self.log(format!("Jog failed: {e}")),
                    }
                }
            }
            Cmd::JogStop => {
                // A jog waiting for the brake to finish is cancelled too.
                self.deferred.retain(|c| !matches!(c, Cmd::JogStart { .. }));
                let held = self.hw_jog.take();
                let jog = self.jog.take();
                // Gentle stop: slow down at the axes' acceleration after what
                // is queued, instead of the controller's own (hard) brake.
                // Not for Z down (material detect wants it short) or while
                // finding the bed size.
                // Let go within the first JOG_SHORT_MM (lining up): stop at once.
                let short = held.is_some_and(|j| j.dist < JOG_SHORT_MM);
                if let (Some(j), Some((_, feed)), true) = (held, jog, self.cfg.jog_gentle_stop && !short && self.measure.is_none() && self.hw.is_some()) {
                    if j.v[2] >= -1e-6 {
                        let (lo, hi) = jog_bounds(&self.cfg, self.st.homed_axes, false);
                        let d = self.hw.as_mut().unwrap();
                        let plan = gentle_stop(&self.cfg, j.v, j.next, feed, lo, hi);
                        let mut from = j.next;
                        let mut err = None;
                        for (to, f) in plan {
                            if let Err(e) = d.jog_segment(from, to, f) {
                                err = Some(e.to_string());
                                break;
                            }
                            from = to;
                        }
                        if err.is_some() {
                            let _ = d.smooth_stop();
                        }
                        if let Some(e) = err {
                            self.log(format!("Stop failed: {e}"));
                        }
                        self.hw_braking = true;
                        self.brake_still = 0;
                        return;
                    }
                }
                if jog.is_some() {
                    if let Some(d) = &mut self.hw {
                        if let Err(e) = d.smooth_stop() {
                            self.log(format!("Stop failed: {e}"));
                        }
                        self.hw_braking = true;
                        self.brake_still = 0;
                    }
                }
                if self.st.run == RunState::Jogging && !self.hw_braking && self.osc.is_none() {
                    self.st.run = RunState::Idle;
                }
            }
            Cmd::ShiftXY { dx, dy } => {
                if !self.idle() || self.st.run != RunState::Idle {
                    self.log("Not now: the machine is busy");
                    return;
                }
                if let Some(d) = &mut self.hw {
                    let k = d.kin();
                    // mm = sign·(steps − origin)/spm: a lower origin reads higher.
                    let sx = (dx * k.spm[0]).round() as i32;
                    let sy = (dy * k.spm[1]).round() as i32;
                    d.origin[0] -= k.sign[0] * sx;
                    d.origin[1] -= k.sign[1] * sy;
                    if k.slave_y {
                        d.origin[3] -= k.sign[3] * sy;
                    }
                    let mm = [self.st.pos[0] + dx, self.st.pos[1] + dy, self.st.pos[2]];
                    d.set_tracked_position(mm);
                }
                self.st.pos[0] += dx;
                self.st.pos[1] += dy;
                self.limit_prev_pos = self.st.pos;
                self.log(format!("Machine X / Y now read {dx:+.1} / {dy:+.1} mm from before"));
            }
            Cmd::StepJog { target, feed } => {
                // A press while it is still moving is ignored.
                if self.hw_braking || self.target.is_some() || self.jog.is_some() || self.st.run != RunState::Idle {
                    return;
                }
                self.handle(Cmd::MoveTo { target, feed });
            }
            Cmd::MoveTo { target, feed } => {                if self.program.is_some() || self.hw_job.is_some() || self.hw_home.is_some() || self.osc.is_some() || !self.hw_motion_allowed() {
                    return;
                }
                let p = self.st.pos;
                let mut t = [target[0].unwrap_or(p[0]), target[1].unwrap_or(p[1]), target[2].unwrap_or(p[2])];
                // Lowest Z: a go-to never takes the torch below it.
                let floor = self.cfg.z.soft_min;
                if t[2] < floor && t[2] < p[2] - 1e-6 {
                    self.log(format!("Z held at lowest Z ({floor:.1} mm)"));
                    t[2] = floor.min(p[2]);
                }
                // Top of travel: a go-to never drives Z past it.
                let top = self.cfg.z.soft_max;
                if self.st.homed_axes[2] && t[2] > top && t[2] > p[2] + 1e-6 {
                    self.log(format!("Z held at the top of travel ({top:.1} mm)"));
                    t[2] = top.max(p[2]);
                }
                // Soft limits: a go-to stops at them (homed axes; one already
                // outside may still come back in).
                if self.cfg.soft_limits && self.measure.is_none() {
                    let lim = [(self.cfg.x.soft_min, self.cfg.x.soft_max), (self.cfg.y.soft_min, self.cfg.y.soft_max)];
                    for (i, (lo, hi)) in lim.into_iter().enumerate() {
                        if !self.st.homed_axes[i] {
                            continue;
                        }
                        let held = if t[i] > hi && t[i] > p[i] {
                            hi.max(p[i])
                        } else if t[i] < lo && t[i] < p[i] {
                            lo.min(p[i])
                        } else {
                            t[i]
                        };
                        if held != t[i] {
                            self.log(format!("{} held at the soft limit ({held:.1} mm)", ["X", "Y"][i]));
                            t[i] = held;
                        }
                    }
                }
                let lowers_z = t[2] < p[2] - 1e-6;
                if lowers_z && self.material_closed() {
                    self.log("Material detect is closed: Z can't go lower (jog Z up to clear it)");
                    return;
                }
                if let Some(end) = self.limit_blocks([t[0] - p[0], t[1] - p[1], 0.0]) {
                    self.log(format!("Limit {end} switch is closed: can't move further onto it"));
                    return;
                }
                self.z_down_goto = lowers_z;
                let feed = self.safe_feed([(t[0] - p[0]).abs() > 1e-6, (t[1] - p[1]).abs() > 1e-6, (t[2] - p[2]).abs() > 1e-6], feed);
                if let Some(d) = &mut self.hw {
                    d.set_tracked_position(p);
                    if let Err(e) = d.move_planned(t, feed) {
                        self.log(format!("Move failed: {e}"));
                    } else {
                        self.st.run = RunState::Jogging;
                        self.hw_braking = true; // idle again once it comes to rest
                        self.brake_still = 0;
                        self.goto_check = Some(t);
                    }
                } else {
                    self.target = Some((t, feed));
                    self.st.run = RunState::Jogging;
                }
            }
            Cmd::Run { ops, start_at, work_z, label } => {
                // Forced inputs (debug) stay forced through a job.
                if self.program.is_some() || self.hw_job.is_some() || self.hw_home.is_some() || self.osc.is_some() || !self.hw_motion_allowed() {
                    return;
                }
                if self.measure.is_some() {
                    return;
                }
                if let Some(k) = (0..6).find(|&k| self.st.limits[k]) {
                    self.log(format!("Not started: limit {} switch is closed – jog off it first", LIMIT_ENDS[k]));
                    return;
                }
                // Expander outputs / inputs in the steps: the board must be there.
                let needs_exp = ops.iter().any(|o| {
                    matches!(o, Op::ExpOutput { .. } | Op::ExpWait { .. } | Op::SkipUnless { src: mp_core::config::InSrc::Expander(_), .. })
                });
                let exp_ok = matches!(self.exp.view.link, ExpLink::Connected { .. } | ExpLink::Simulated);
                if needs_exp && !exp_ok {
                    self.log("Not started: the expander isn't connected (the steps use its inputs / outputs)");
                    return;
                }
                // Settings → Expander: "Needed for jobs".
                if self.cfg.expander.enabled && self.cfg.expander.required && label.starts_with("Job") && !exp_ok {
                    self.log("Not started: the expander isn't connected");
                    self.st.notice = ("Expander not connected".into(), "Settings → Expander says it's needed for jobs. Check its USB cable and COM port, then start again.".into());
                    self.st.notice_seq += 1;
                    return;
                }
                // Heights below the lowest Z are held at it: say so once.
                let floor = self.cfg.z.soft_min;
                let low = ops.iter().filter_map(|o| match *o {
                    Op::Z { height, .. } | Op::ZAtLeast { height, .. } => Some(height),
                    _ => None,
                }).fold(f64::INFINITY, f64::min);
                if low < floor - 1e-6 {
                    self.log(format!("Z held at lowest Z ({floor:.1} mm), job asks for {low:.1} mm. Check work Z 0 and heights."));
                }
                // Expander inputs set to "Required" (air pressure…) must be
                // on for anything that fires the torch.
                if ops.iter().any(|o| matches!(o, Op::TorchOn { .. })) {
                    if let Some(name) = self.missing_required() {
                        self.log(format!("Not started: {name} is off (expander input set to \"Required\")"));
                        return;
                    }
                    if self.blocked_by_rule("started") {
                        self.pause_at_start = false;
                        return;
                    }
                    self.jobs_started += 1;
                }
                // The torch is off when anything starts: a manual fire (button,
                // gamepad, input held) is switched off first.
                self.held_output = [false; 2 + EXP_MAX];
                if self.st.torch {
                    self.handle(Cmd::Output { n: TORCH, on: false });
                    self.log("Torch was on: switched off before starting");
                }
                for n in [1u8, 2] {
                    let mode = if n == 1 { self.cfg.io.out1 } else { self.cfg.io.out2 };
                    let on = if n == 1 { self.st.out1 } else { self.st.out2 };
                    if on && mode == mp_core::config::OutputMode::PlasmaOnOff {
                        self.handle(Cmd::Output { n, on: false });
                    }
                }
                let start_at = start_at.min(ops.len());
                self.restarts = Restarts::default();
                self.st.op_total = ops.len();
                self.st.op_index = start_at;
                self.st.elapsed = Duration::ZERO;
                self.st.run = RunState::Running;
                self.paused = false;
                self.jog = None;
                self.target = None;
                self.air_off_at = None;
                self.log(format!("{label} started ({} operations)", ops.len() - start_at));
                self.st.probe_pts.clear();
                self.st.z_nudge = 0.0;
                self.run_map = match &self.zmap {
                    // THC on: it owns Z, the map is left alone.
                    Some(m) if label.starts_with("Job") && !self.cfg.thc.active() => Some((m.clone(), work_z)),
                    _ => None,
                };
                use mp_core::heightmap::MapSense;
                self.map_sense = label.starts_with("Height map").then(|| match self.cfg.height_map.sense {
                    MapSense::Machine if self.cfg.sensing.floating_switch => MapSense::Floating,
                    MapSense::Machine => MapSense::Ohmic,
                    s => s,
                });
                self.map_retries = self.cfg.height_map.retries;
                if let Some((m, _)) = &self.run_map {
                    let reach = self.cfg.height_map.reach.max(1.0);
                    let past = ops.iter().any(|o| matches!(o, Op::Cut { to, .. } if !m.covers(*to, reach)));
                    self.log(if past { "Height map on. The job goes past its edge: held level there" } else { "Height map on" });
                }
                if self.hw.is_some() {
                    self.start_hw_job(ops, start_at, work_z, label);
                } else {
                    // Starting part-way: outputs that would be on by then go on first.
                    let (ops, map) = if start_at > 0 { resume_ops(&ops, start_at) } else { (ops, vec![]) };
                    self.sim_work_z = work_z;
                    self.sim_cut = None;
                    self.sim_v = 0.0;
                    self.program = Some(Program { ops, idx: 0, wait_until: None, homing: false, started: Instant::now(), label, map });
                }
                // A RUN / STOP screen came up as it started: wait for the answer.
                if std::mem::take(&mut self.pause_at_start) {
                    self.handle(Cmd::Pause);
                }
            }
            Cmd::Pause => {
                if let Some(job) = &mut self.hw_job {
                    if !job.pausing && !job.paused {
                        job.pausing = true;
                        job.still = 0;
                        job.arc_wait = None;
                        job.arc_retry_at = None;
                        job.arc_tries = 0;
                        if job.probe.take().is_some() {
                            // Probe again on resume.
                            job.paused_at = job.map.get(job.next_op).copied();
                            self.st.probing = false;
                        }
                        let d = self.hw.as_mut().unwrap();
                        let r = d.halt(); // torch off, brake, discard queue
                        self.st.torch = false;
                        self.st.run = RunState::Paused;
                        self.pause_outputs();
                        self.log(match r {
                            Ok(()) => "Pausing – braking to a stop".to_string(),
                            Err(e) => format!("Pause failed: {e}"),
                        });
                    }
                    return;
                }
                if self.program.as_ref().is_some_and(|p| !p.homing) {
                    // A "Wait for input" step starts its wait again on Resume.
                    if let (Some((.., op)), Some(p)) = (self.sim_exp_wait.take(), self.program.as_mut()) {
                        p.idx = op;
                    }
                    // Stopped part-way along a cut: that cut runs again on
                    // resume, from where the head is (so a re-fire or a
                    // restart of the path can come first).
                    if let Some(p) = self.program.as_mut() {
                        if self.target.is_some() && p.idx > 0 && cutting_at(&p.ops, p.idx - 1) {
                            p.idx -= 1;
                            self.target = None;
                        }
                    }
                    self.paused = true;
                    self.st.torch = false;
                    self.st.run = RunState::Paused;
                    self.pause_outputs();
                    self.log("Paused");
                }
            }
            Cmd::Resume | Cmd::ResumePathStart => {
                let path_start = matches!(c, Cmd::ResumePathStart);
                if self.st.estop {
                    self.log("Blocked: E-STOP – release it and press Unlock");
                    return;
                }
                if let Some(name) = self.missing_required() {
                    self.log(format!("Not resumed: {name} is off (expander input set to \"Required\")"));
                    return;
                }
                let fires = self.program.as_ref().is_some_and(|p| p.ops.iter().any(|o| matches!(o, Op::TorchOn { .. })))
                    || self.hw_job.as_ref().is_some_and(|j| j.orig.iter().any(|o| matches!(o, Op::TorchOn { .. })));
                if self.st.run == RunState::Paused && fires && self.blocked_by_rule("resumed") {
                    return;
                }
                if self.hw_job.as_ref().is_some_and(|j| j.paused) {
                    if path_start {
                        if let Some(j) = &mut self.hw_job {
                            j.paused_at = j.paused_at.map(|t| path_start_of(&j.orig, t));
                        }
                        self.log("Starting this path again");
                    }
                    self.resume_hw_job();
                    return;
                }
                if self.program.is_some() && self.paused {
                    self.paused = false;
                    if let Some(p) = &mut self.program {
                        let t = p.idx;
                        if path_start {
                            p.idx = path_start_of(&p.ops, t);
                            self.st.torch = false;
                            log_line(&mut self.st.log, "Starting this path again".into());
                        } else if cutting_at(&p.ops, t) {
                            // Mid-cut: up, probe again, pierce, carry on.
                            let (extra, _) = resume_ops(&p.ops, t);
                            let extra: Vec<Op> = extra.into_iter().take_while(|o| !matches!(o, Op::Cut { .. })).collect();
                            if p.map.is_empty() {
                                p.map = (0..p.ops.len()).collect();
                            }
                            let mi = p.map.get(t).copied().unwrap_or(t);
                            let n = extra.len();
                            p.ops.splice(t..t, extra);
                            p.map.splice(t..t, std::iter::repeat_n(mi, n));
                            self.st.torch = false;
                        } else {
                            // The sim turned the torch off on pause: re-fire if it was on.
                            let cutting = p.ops[..p.idx].iter().rev().find_map(|o| match o {
                                Op::TorchOn { .. } => Some(true),
                                Op::TorchOff => Some(false),
                                _ => None,
                            });
                            self.st.torch = cutting == Some(true);
                        }
                    }
                    // Marking outputs a pause switched off come back on
                    // (starting the path again switches them as it goes).
                    let (outs, exp) = std::mem::take(&mut self.paused_outs);
                    if !path_start {
                        for n in outs {
                            self.set_out_state(n, true);
                        }
                        self.exp_manual |= exp;
                    }
                    self.st.run = if self.program.as_ref().is_some_and(|p| p.homing) { RunState::Homing } else { RunState::Running };
                    self.log("Resumed");
                }
            }
            Cmd::Stop => {
                self.st.stop_seq += 1;
                self.goto_check = None;
                self.z_down_goto = false;
                let was = !self.idle() || self.st.run != RunState::Idle;
                let job = self.program.as_ref().is_some_and(|p| !p.homing) || self.hw_job.is_some();
                self.program = None;
                self.target = None;
                self.jog = None;
                self.hw_jog = None;
                self.paused = false;
                self.hw_job = None;
                self.st.probing = false;
                if self.hw_home.take().is_some() {
                    self.log("Homing aborted");
                }
                if let Some(o) = self.osc.take() {
                    self.log(format!("Backlash test stopped after {} cycles", o.cycles));
                    self.st.backlash = None;
                }
                self.deferred.clear();
                self.brake_still = 0;
                self.sim_exp_wait = None;
                // Manual expander outputs marked "off on STOP" go off.
                for (i, o) in self.cfg.expander.outputs.iter().enumerate().take(EXP_MAX) {
                    if o.off_on_stop {
                        self.exp_manual &= !(1 << i);
                    }
                }
                self.st.torch = false;
                self.st.run = RunState::Idle;
                // STOP ends the job: every job output goes off, except the air
                // solenoid, which keeps cooling the torch for a while.
                let air = self.cfg.io.air_outputs();
                if let Some(d) = &mut self.hw {
                    let r = d.halt();
                    if !air.contains(&2) {
                        let _ = d.set_output_now(2, false);
                    }
                    if let Err(e) = r {
                        self.log(format!("STOP command failed: {e}"));
                    }
                    self.hw_braking = true;
                }
                if !air.contains(&2) {
                    self.st.out2 = false;
                }
                if !air.contains(&1) {
                    self.st.out1 = false;
                }
                // Expander outputs the job or a macro switched on go off.
                self.exp_manual &= !std::mem::take(&mut self.exp_by_ops);
                self.paused_outs = (vec![], 0);
                if job {
                    self.schedule_air_off();
                }
                if was {
                    self.log("STOP");
                }
                if self.measure.take().is_some() {
                    self.st.measuring = false;
                    self.st.measure_end = None;
                    self.st.measure_err = "stopped".into();
                    self.st.travel_seq += 1;
                    self.log("Find max bed size: stopped");
                }
            }
            Cmd::MeasureTravel => {
                if self.measure.is_some() || self.program.is_some() || self.hw_job.is_some() || self.hw_home.is_some() || !self.hw_motion_allowed() {
                    return;
                }
                // Y: the second motor's switches count as well.
                let fitted = |k: usize| !self.cfg.limit_inputs(k).is_empty() || (k >= 2 && !self.cfg.limit_inputs(k + 2).is_empty());
                let mut todo = VecDeque::new();
                for axis in 0..2 {
                    let lo = axis * 2;
                    // Only axes with a switch at both ends.
                    if !(fitted(lo) && fitted(lo + 1)) {
                        continue;
                    }
                    // The end it is nearer (the home side, once homed) first.
                    let a = [&self.cfg.x, &self.cfg.y][axis];
                    let near_min = self.st.pos[axis] < (a.soft_min + a.soft_max) / 2.0;
                    if near_min {
                        todo.extend([lo, lo + 1]);
                    } else {
                        todo.extend([lo + 1, lo]);
                    }
                }
                let why = if todo.is_empty() {
                    Some("it needs limit switches at both ends of X or Y (Settings → Limits)".to_string())
                } else if !todo.iter().all(|&k| self.st.homed_axes[LimitsConfig::end_axis(k).0]) {
                    Some("home the machine first, so it knows which end is which".to_string())
                } else {
                    None
                };
                if let Some(why) = why {
                    self.st.measure_err = why.clone();
                    self.st.travel_seq += 1;
                    self.log(format!("Find max bed size: {why}"));
                    return;
                }
                self.log(format!(
                    "Finding the max bed size: {} – press STOP to cancel",
                    todo.iter().map(|&k| LIMIT_ENDS[k]).collect::<Vec<_>>().join(", ")
                ));
                self.st.measuring = true;
                self.st.measure_found = [None; 6];
                self.st.measure_err.clear();
                self.measure = Some(Measure { todo, end: None, backing: false, found: [None; 6], from: 0.0, tries: 0 });
            }
            Cmd::Output { n, on } => {
                if on && !self.hw_motion_allowed() {
                    return;
                }
                if let Some(d) = &mut self.hw {
                    let r = if n == TORCH { d.set_torch_now(on) } else { d.set_output_now(n, on) };
                    if let Err(e) = r {
                        self.log(format!("Output failed: {e}"));
                        return;
                    }
                }
                self.set_out_state(n, on);
            }
            Cmd::Home(axes) => {
                self.release_forced();
                // Never refuse silently: say why homing did not start.
                if !self.idle() {
                    let busy = if self.hw_braking { "still stopping" } else if self.hw_home.is_some() { "already homing" } else if self.jog.is_some() || self.hw_jog.is_some() { "jogging" } else { "busy" };
                    self.home_refused(&format!("The machine is {busy}. Wait for it to stop, then home again."));
                    return;
                }
                if !self.hw_motion_allowed() {
                    let why = if self.st.estop { "E-STOP is on: release it and press Unlock, then home." } else { "Motion on the real controller is off (Settings → Software)." };
                    self.home_refused(why);
                    return;
                }
                if self.hw.is_some() {
                    if !self.cfg.home_switches {
                        self.home_refused("Homing needs switches: tick \"Homing switches fitted\" in Settings → Machine.");
                        return;
                    }
                    if !self.st.diag.is_some_and(|g| g.params_loaded()) {
                        self.home_refused("The controller's inputs are not read yet. Wait a moment, or Disconnect / Connect, then home again.");
                        return;
                    }
                    let kin = self.hw.as_ref().unwrap().kin();
                    match Homing::new(&self.cfg, &kin, &axes) {
                        Ok(h) => {
                            self.hw_home = Some(h);
                            self.st.run = RunState::Homing;
                        }
                        Err(e) => self.home_refused(&e),
                    }
                    return;
                }
                let c = &self.cfg;
                let order = if axes.is_empty() { c.homing_sequence.clone() } else { axes };
                let [dx, dy] = c.homing.corner.dirs();
                let mut p = self.st.pos;
                let mut ops = vec![];
                let mut homed = self.st.homed_axes;
                for a in order {
                    match a {
                        Axis::Z => {
                            p[2] = if c.homing.z_up { c.z.soft_max } else { c.z.soft_min };
                            ops.push(Op::Z { height: p[2], feed: c.z.homing_speed });
                            homed[2] = true;
                        }
                        Axis::X => {
                            p[0] = if dx < 0 { c.x.soft_min } else { c.x.soft_max };
                            ops.push(Op::Cut { to: mp_core::Point::new(p[0], p[1]), feed: c.x.homing_speed, thc: false });
                            homed[0] = true;
                        }
                        Axis::Y => {
                            p[1] = if dy < 0 { c.y.soft_min } else { c.y.soft_max };
                            ops.push(Op::Cut { to: mp_core::Point::new(p[0], p[1]), feed: c.y.homing_speed, thc: false });
                            homed[1] = true;
                        }
                        Axis::A => {}
                    }
                }
                // Homed (green) only once the homing has run to its end.
                self.sim_home_axes = homed;
                self.st.run = RunState::Homing;
                self.program = Some(Program { ops, idx: 0, wait_until: None, homing: true, started: Instant::now(), label: "Homing".into(), map: vec![] });
                self.log("Homing (simulated)");
            }
            Cmd::Unlock => {
                if !self.st.estop {
                    // Not an E-STOP: a controller left holding its brake.
                    if let Some(d) = &mut self.hw {
                        match d.send(Command::Resume) {
                            Ok(_) => self.log("Controller unlocked"),
                            Err(e) => self.log(format!("Unlock: {e}")),
                        }
                    }
                    return;
                }
                if self.st.estop_input {
                    self.log("Unlock: the E-STOP input is still active – release it first");
                    return;
                }
                self.st.estop = false;
                if let Some(d) = &mut self.hw {
                    // The controller stays stopped after the halt until told to resume.
                    if let Err(e) = d.send(Command::Resume) {
                        self.log(format!("Unlock: {e}"));
                    }
                }
                self.log("Unlocked after E-STOP");
            }
            Cmd::Backlash { axis, dist, feed } => {
                if !self.idle() || axis > 2 || dist.abs() < 1e-3 || !self.hw_motion_allowed() {
                    return;
                }
                let a = self.st.pos;
                let mut b = a;
                b[axis] += dist;
                if let Some(d) = &mut self.hw {
                    d.set_tracked_position(a);
                    if let Err(e) = d.send(Command::Resume) {
                        self.log(format!("Backlash test failed: {e}"));
                        return;
                    }
                }
                self.osc = Some(Osc { axis, a, b, to_b: true, feed, cycles: 0 });
                self.st.backlash = Some((axis, 0));
                self.st.run = RunState::Jogging;
                self.log(format!("Backlash test: {} back and forth {dist:.2} mm until STOP", ["X", "Y", "Z"][axis]));
            }
        }
    }

    /// A general input (Input 1/2) changed: `pressed` = it closed.
    fn input_action(&mut self, mode: InputMode, pressed: bool, slot: usize) {
        let running = matches!(self.st.run, RunState::Running | RunState::Homing);
        let paused = self.st.run == RunState::Paused;
        let request = |w: &mut Worker, a: InputMode| {
            w.st.input_seq += 1;
            w.st.input_action = a;
        };
        match mode {
            InputMode::Unused | InputMode::ArcOk => {}
            InputMode::MarkerHold if self.cfg.io.pen_output().is_none() => {}
            InputMode::TorchHold | InputMode::ScribeHold | InputMode::MarkerHold => {
                let n = match mode {
                    InputMode::TorchHold => TORCH,
                    InputMode::ScribeHold => self.cfg.io.marker_output(),
                    _ => self.cfg.io.pen_output().unwrap_or(2),
                };
                if pressed && self.idle() {
                    self.held_output[slot] = true;
                    let name = if slot < 2 { format!("Input {}", slot + 1) } else { format!("Expander input {}", slot - 1) };
                    self.log(format!("{name}: output {n} on while held"));
                    self.handle(Cmd::Output { n, on: true });
                } else if !pressed && self.held_output[slot] {
                    self.held_output[slot] = false;
                    self.handle(Cmd::Output { n, on: false });
                }
            }
            _ if !pressed => {}
            InputMode::Stop => self.handle(Cmd::Stop),
            InputMode::Pause if running => self.handle(Cmd::Pause),
            InputMode::Pause | InputMode::Start if paused => self.handle(Cmd::Resume),
            InputMode::Pause => {}
            InputMode::Start if self.idle() => request(self, InputMode::Start),
            InputMode::Start => {}
            InputMode::StartPause if running => self.handle(Cmd::Pause),
            InputMode::StartPause if paused => self.handle(Cmd::Resume),
            InputMode::StartPause if self.idle() => request(self, InputMode::Start),
            InputMode::StartPause => {}
            InputMode::Macro(i) if self.idle() => request(self, InputMode::Macro(i)),
            InputMode::Macro(_) => {}
        }
    }

    /// Safety inputs and input actions, after each diagnostics poll.
    fn check_inputs(&mut self, g: Diag) {
        if !g.params_loaded() {
            return;
        }
        // Logic rules see the new inputs first, while the machine is still
        // in the state it was in (moving, cutting...): an input's own action
        // (e.g. Stop) must not change the state before the rule looks.
        self.tick_rules();
        // E-STOP latches: after the button is released the machine stays
        // locked until the user presses Unlock.
        let estop = self.cfg.io.use_estop && g.input(IN_ESTOP);
        if estop && !self.st.estop_input {
            self.st.estop_input = true;
            if !self.st.estop {
                self.handle(Cmd::Stop);
                self.st.estop = true;
                self.log("E-STOP: everything stopped – release it and press Unlock");
            }
        } else if !estop && self.st.estop_input {
            self.st.estop_input = false;
            if self.st.estop {
                self.log("E-STOP released – press Unlock to carry on");
            }
        }
        // Material detect closed while jogging / going down: stop Z there.
        if self.z_down_moving() && self.material_closed() {
            self.stop_z_down();
        }
        let now = (g.flags & 0xFF) as u8;
        // The first reading is the starting state, not a button press.
        let Some(was) = self.last_inputs.replace(now) else { return };
        let rose = |i: usize| now & (1 << i) != 0 && was & (1 << i) == 0;
        let job_running = self.hw_job.as_ref().is_some_and(|j| !j.pausing && !j.paused)
            || (self.program.as_ref().is_some_and(|p| !p.homing) && !self.paused);
        // With E-STOP active (or every input dropping at once in a power cut)
        // a collision means nothing more: everything is stopped already.
        if self.cfg.io.use_collision && rose(IN_COLLISION) && !self.st.estop && !self.st.estop_input {
            if job_running {
                self.handle(Cmd::Pause);
                self.log("Collision input: job paused – check the torch, then Resume");
                self.notice("Collision", "The torch hit something (collision input). The job is paused: check the torch and the plate, then Resume.");
            } else if !self.idle() {
                self.handle(Cmd::Stop);
                self.log("Collision input: stopped");
                self.notice("Collision", "The torch hit something (collision input). The machine stopped: check the torch and the plate.");
            }
        }
        // The Z home switch doubles as a limit switch outside homing (the X /
        // Y / Y2 home switches are the limit switches on their home ends:
        // tick_limits).
        let homing = self.hw_home.is_some() || self.program.as_ref().is_some_and(|p| p.homing);
        if self.cfg.home_switches && self.cfg.io.home_limits && !homing {
            let tripped = rose(2).then_some("Z");
            if let Some(name) = tripped {
                if !self.idle() || self.st.run != RunState::Idle {
                    self.handle(Cmd::Stop);
                    self.log(format!("Limit {name} (home switch) hit: stopped. Jog off it."));
                } else {
                    self.log(format!("Limit: {name} home switch closed"));
                }
            }
        }
        self.check_arc(g);
        for (slot, &i) in IN_GENERAL.iter().enumerate() {
            // An input wired to the second Y switch has no other job.
            if self.cfg.homing.dual_y && self.cfg.homing.y2_input == i {
                continue;
            }
            let changed = (now ^ was) & (1 << i) != 0;
            if changed {
                let mode = if slot == 0 { self.cfg.io.in1 } else { self.cfg.io.in2 };
                self.input_action(mode, now & (1 << i) != 0, slot);
            }
        }
    }

    /// Lost arc: the torch output is on during a job, ARC OK was there, and
    /// it has now been missing for 3 polls in a row (~0.1 s) → pause. Resume
    /// re-pierces where the cut stopped.
    fn check_arc(&mut self, g: Diag) {
        // ARC OK: the Plasma Interface's arc-voltage flag when it fires the
        // torch, else an input set to "ARC OK".
        let rs485 = self.cfg.thc.torch_via_rs485();
        let input = IN_GENERAL.iter().zip([self.cfg.io.in1, self.cfg.io.in2]).find(|(_, m)| *m == InputMode::ArcOk).map(|(&i, _)| i);
        let firing = if rs485 { g.plasma_start() } else { g.output(1) };
        let cutting = self.hw_job.as_ref().is_some_and(|j| !j.pausing && !j.paused && j.probe.is_none() && j.arc_wait.is_none()) && firing;
        let watch = self.cfg.io.arc_loss_pause || self.cfg.thc.arc_auto_restart;
        // With the Plasma Interface the arc voltage itself tells: under
        // ARC_GONE_V (0 V when the arc is out) = no arc. That decides when it
        // is read; else the ARC OK flag / input.
        let by_volts = (self.cfg.thc.interface_enabled && g.rs485_ok()).then(|| arc_present(g.arc_raw));
        let by_flag = if rs485 { Some(g.arc_on_rs485()) } else { input.map(|i| g.input(i)) };
        // Torch switched on by hand (no job): once there was an arc and it
        // goes out, switch the torch off, so the button, the lamps and the
        // flame on screen all show it.
        if self.hw_job.is_none() && self.program.is_none() && firing && (by_volts.is_some() || by_flag.is_some()) {
            if by_volts.or(by_flag).unwrap_or(true) {
                self.arc_seen = true;
                self.arc_low = 0;
            } else if self.arc_seen {
                self.arc_low += 1;
                if self.arc_low >= 3 {
                    self.arc_seen = false;
                    self.arc_low = 0;
                    self.handle(Cmd::Output { n: TORCH, on: false });
                    self.log("Arc went out – torch switched off");
                }
            }
            return;
        }
        if !(cutting && watch && (by_volts.is_some() || by_flag.is_some())) {
            self.arc_seen = false;
            self.arc_low = 0;
            return;
        }
        let arc_ok = by_volts.or(by_flag).unwrap_or(true);
        if arc_ok {
            self.arc_seen = true;
            self.arc_low = 0;
        } else if self.arc_seen {
            self.arc_low += 1;
            if self.arc_low >= 3 {
                self.arc_seen = false;
                self.arc_low = 0;
                self.arc_lost();
            }
        }
    }

    /// A built-in warning screen for the operator.
    fn notice(&mut self, title: &str, text: &str) {
        self.st.notice = (title.to_string(), text.to_string());
        self.st.notice_seq += 1;
    }

    fn notice_restarts_used(&mut self, why: &str) {
        log_line(&mut self.st.log, format!("Restarts used up: {why}"));
        self.notice("Arc lost", ARC_LOST_TEXT);
    }

    /// The arc went out mid-cut. ARC auto restart off: pause (Resume
    /// re-pierces). On: re-fire in the kerf (real controller: once it has
    /// braked, see `restart_hw_job`).
    fn arc_lost(&mut self) {
        if !self.cfg.thc.arc_auto_restart {
            if self.cfg.io.arc_loss_pause {
                self.handle(Cmd::Pause);
                self.log("Arc lost: job paused");
                self.notice("Arc lost", ARC_LOST_TEXT);
            } else {
                self.log("Arc lost (\"Pause when the arc is lost\" and ARC auto restart are off)");
                self.notice(
                    "Arc lost",
                    "Arc went out. The job is still running but not cutting. Turn on ARC auto restart (Electronics) or Pause when the arc is lost (I/O & macros).",
                );
            }
            return;
        }
        if let Some(job) = &mut self.hw_job {
            job.restart_pending = true;
            self.handle(Cmd::Pause);
            self.log("Arc lost – stopping to restart it");
            return;
        }
        let cfg = self.cfg.thc.clone();
        let Some(p) = &self.program else { return };
        let t = p.idx.saturating_sub(1);
        let plan = plan_restart(&p.ops, t, self.st.pos, &cfg);
        let plan = match plan {
            Restart::Refire(..) => match self.restarts.take(&cfg, self.sim_path) {
                Ok(m) => {
                    self.log(format!("Arc lost – backing up {:.1} mm and re-firing in the kerf ({m})", cfg.restart_backup_mm));
                    plan
                }
                Err(why) => {
                    self.handle(Cmd::Pause);
                    self.log(format!("Arc lost again: job paused ({why})"));
                    self.notice_restarts_used(&why);
                    return;
                }
            },
            Restart::Skip(_) => {
                self.log(format!("Arc lost less than {:.1} mm from the end of the contour – going on to the next one", cfg.restart_skip_end_mm));
                plan
            }
            Restart::No => {
                self.handle(Cmd::Pause);
                self.log("Arc lost: job paused");
                self.notice("Arc lost", ARC_LOST_TEXT);
                return;
            }
        };
        let p = self.program.as_mut().unwrap();
        match plan {
            Restart::Refire(ops, map) => {
                let map = if p.map.is_empty() { map } else { map.iter().map(|&i| p.map.get(i).copied().unwrap_or(i)).collect() };
                p.ops = ops;
                p.map = map;
                p.idx = 0;
            }
            Restart::Skip(i) => p.idx = i,
            Restart::No => {}
        }
        p.wait_until = None;
        self.target = None;
        self.sim_cut = None;
        self.sim_v = 0.0;
        self.st.torch = false;
    }

    /// Real controller, the job has braked after a lost arc: re-fire in the
    /// kerf, skip to the next contour, or stay paused. True: running again.
    fn restart_hw_job(&mut self) -> bool {
        let cfg = self.cfg.thc.clone();
        let Some(job) = &mut self.hw_job else { return false };
        let Some(t) = job.paused_at else { return false };
        let path = job.orig[..=t.min(job.orig.len().saturating_sub(1))].iter().rposition(|o| matches!(o, Op::PathStart { .. })).unwrap_or(0);
        let (ops, map, msg) = match plan_restart(&job.orig, t, self.st.pos, &cfg) {
            Restart::Refire(ops, map) => match self.restarts.take(&cfg, path) {
                Ok(m) => (ops, map, format!("Backing up {:.1} mm and re-firing in the kerf ({m})", cfg.restart_backup_mm)),
                Err(why) => {
                    log_line(&mut self.st.log, format!("Arc lost again: job paused ({why})"));
                    self.notice_restarts_used(&why);
                    return false;
                }
            },
            Restart::Skip(i) => {
                let (ops, map) = resume_ops(&job.orig, (i + 1).min(job.orig.len()));
                (ops, map, format!("Less than {:.1} mm of the contour left – going on to the next one", cfg.restart_skip_end_mm))
            }
            Restart::No => {
                log_line(&mut self.st.log, "Arc lost: job paused".into());
                self.notice("Arc lost", ARC_LOST_TEXT);
                return false;
            }
        };
        job.ops = ops;
        job.map = map;
        job.next_op = 0;
        job.exp_wait = None;
        job.dwell_until = None;
        let d = self.hw.as_mut().unwrap();
        d.set_tracked_position(self.st.pos);
        compile_chunk(d, job, self.st.pos);
        if let Err(e) = d.send(Command::Resume) {
            log_line(&mut self.st.log, format!("Restart failed: {e} – job paused"));
            return false;
        }
        job.paused = false;
        job.paused_at = None;
        job.still = 0;
        self.st.run = RunState::Running;
        self.paused_outs = (vec![], 0);
        log_line(&mut self.st.log, msg);
        true
    }

    /// Offline simulator. Returns true while something is moving.
    /// Simulated arc voltage and height control for this tick (`dts`
    /// simulated seconds). THC moves Z during cutting moves that have it on.
    fn sim_thc(&mut self, dts: f64) {
        use crate::thc::{self, ThcState, ThcView};
        self.sim_clock += dts;
        let p = self.st.pos;
        let plate = self.sim_work_z + sim_plate_dz(self.sim_sheet, self.sim_plate, p[0], p[1]);
        let running = self.program.as_ref().is_some_and(|p| !p.homing) && !self.paused;
        let mut view = ThcView { plate_z: plate, height: p[2] - plate, target: self.thc_target, offset: self.thc_offset, ..Default::default() };
        if !self.st.torch || !running {
            self.st.thc = Some(view);
            return;
        }
        let cut = self.sim_cut.filter(|_| self.target.is_some());
        let ratio = cut.map(|c| (self.sim_v / c.feed).min(1.0)).unwrap_or(0.0);
        let volts = thc::sim_volts(view.height, ratio, self.sim_clock);
        view.volts = volts;
        view.speed_ratio = ratio;
        if cut.is_some_and(|c| c.thc) && self.cfg.thc.enabled && self.cfg.thc.interface_enabled {
            self.sim_arc_t += dts;
            if self.sim_arc_t < thc::THC_DELAY_S {
                view.state = ThcState::Waiting;
            } else {
                if self.thc_target <= 0.0 {
                    // Auto: hold the voltage the cut settled at.
                    self.thc_target = volts.round();
                    self.st.thc_learned = (self.thc_target, self.st.thc_learned.1 + 1);
                }
                let (vz, s) = thc::control(&self.cfg.thc, volts, self.thc_target, ratio);
                self.st.pos[2] += vz * dts;
                self.thc_offset += vz * dts;
                view.state = s;
            }
        }
        // The torch cannot go into the plate.
        if self.st.pos[2] < plate {
            self.st.pos[2] = plate;
            view.touching = true;
        }
        view.height = self.st.pos[2] - plate;
        view.target = self.thc_target;
        view.offset = self.thc_offset;
        self.st.thc = Some(view);
    }

    fn tick_sim(&mut self, dt: f64) -> bool {
        let warp = if self.program.is_some() && !self.paused { self.sim_speed } else { 1.0 };
        self.sim_thc(dt * warp);
        if let Some((dir, feed)) = self.jog {
            // Same creep, ramp and steering as the real machine.
            let (lo, hi) = jog_bounds(&self.cfg, self.st.homed_axes, self.measure.is_some());
            let (v, dist) = self.sim_jog;
            let (nv, to) = jog_advance(&self.cfg, v, jog_want(dir, feed), self.st.pos, lo, hi, dt, dist < JOG_CREEP_MM);
            self.sim_jog = (nv, dist + dist3(self.st.pos, to));
            self.st.pos = to;
            self.clamp_limits();
            self.st.feed = norm3(nv) * 60.0;
            return true;
        }
        if self.paused {
            return false;
        }
        if self.target.is_none() {
            if let Some(o) = &mut self.osc {
                let t = if o.to_b { o.b } else { o.a };
                if !o.to_b {
                    o.cycles += 1;
                }
                o.to_b = !o.to_b;
                self.target = Some((t, o.feed));
                self.st.backlash = Some((o.axis, o.cycles));
            }
        }
        // Simulated homing on switches: a Home X / Y / Z input closed (I/O
        // card) while that axis drives home is its switch: the axis stops
        // and is homed there, like on the machine.
        if let Some((t, _)) = self.target {
            if self.cfg.home_switches && self.program.as_ref().is_some_and(|p| p.homing) {
                let hit = (0..3).find(|&i| (t[i] - self.st.pos[i]).abs() > 1e-9 && self.st.sim_inputs & (1 << i) != 0);
                if let Some(i) = hit {
                    self.st.pos[i] = t[i];
                    if (0..3).all(|k| (t[k] - self.st.pos[k]).abs() <= 1e-9) {
                        self.target = None;
                    }
                    self.log(format!("Simulated {} home switch closed: {} homed there", ["X", "Y", "Z"][i], ["X", "Y", "Z"][i]));
                }
            }
        }
        if let Some((mut t, feed)) = self.target {
            let speed = if self.program.is_some() { self.sim_speed } else { 1.0 };
            let dts = dt * speed;
            // During a cut with THC, height control owns Z.
            if self.sim_cut.is_some_and(|c| c.thc) {
                t[2] = self.st.pos[2];
            }
            let d = [t[0] - self.st.pos[0], t[1] - self.st.pos[1], t[2] - self.st.pos[2]];
            let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            // Moves ramp at the axes' acceleration: cuts slow down for corners
            // (v_end), the rest come to a stop at their end.
            let acc = if d[0].abs() + d[1].abs() < 1e-9 { self.cfg.z.accel } else { self.cfg.x.accel.min(self.cfg.y.accel) }.max(1.0);
            let v = match self.sim_cut {
                Some(c) => c.feed.min(self.sim_v + acc * dts).min((c.v_end * c.v_end + 2.0 * acc * dist).sqrt()).max(1.0),
                None => (feed / 60.0).min(self.sim_v + acc * dts).min((2.0 * acc * dist).sqrt()).max(1.0),
            };
            self.sim_v = v;
            let step = v * dts;
            self.st.feed = v * 60.0;
            if dist <= step || dist < 1e-9 {
                self.st.pos = t;
                self.target = None;
            } else {
                for i in 0..3 {
                    self.st.pos[i] += d[i] / dist * step;
                }
                return true;
            }
        }
        if self.osc.is_some() {
            return true;
        }
        let Some(prog) = &mut self.program else {
            if self.st.run == RunState::Jogging {
                self.st.run = RunState::Idle;
            }
            self.st.feed = 0.0;
            return false;
        };
        self.st.elapsed = prog.started.elapsed();
        if let Some(w) = prog.wait_until {
            if Instant::now() < w {
                return true;
            }
            prog.wait_until = None;
        }
        // "Wait for input" step: until the expander input is right, or the
        // time is up (then pause; Resume waits again).
        if let Some((n, on, deadline, op)) = self.sim_exp_wait {
            if self.st.exp.input(n) == on {
                self.sim_exp_wait = None;
            } else if Instant::now() >= deadline {
                self.sim_exp_wait = None;
                prog.idx = op;
                self.paused = true;
                self.st.torch = false;
                self.st.run = RunState::Paused;
                let name = self.cfg.expander.in_name(n);
                log_line(&mut self.st.log, format!("{name} did not turn {} in time – job paused, Resume waits again", if on { "on" } else { "off" }));
                return false;
            } else {
                return true;
            }
        }
        // Execute non-motion ops until the next motion or wait.
        while self.target.is_none() && prog.wait_until.is_none() && self.sim_exp_wait.is_none() && prog.idx < prog.ops.len() {
            let op = prog.ops[prog.idx].clone();
            prog.idx += 1;
            if !prog.homing {
                self.st.op_index = prog.map.get(prog.idx - 1).map(|i| i + 1).unwrap_or(prog.idx);
            }
            let p = self.st.pos;
            let fast = self.sim_speed;
            // Height map: this op follows it (scribe / marker paths only if set).
            let follow = self.run_map.is_some() && !mark_op(&prog.ops, prog.idx - 1, &self.cfg);
            if !matches!(op, Op::Cut { .. } | Op::PathStart { .. }) {
                self.sim_cut = None;
                self.sim_v = 0.0;
            }
            match op {
                Op::Rapid(q) | Op::RapidAbs(q) => self.target = Some(([q.x, q.y, p[2]], self.cfg.x.max_speed)),
                Op::Z { height, feed } => {
                    // Uneven plate: heights follow the plate under the torch,
                    // as if a probe had found it.
                    let dz = if prog.homing { 0.0 } else if follow { map_dz(&self.run_map, p[0], p[1]) } else { sim_plate_dz(self.sim_sheet, self.sim_plate, p[0], p[1]) };
                    let z = if prog.homing { height + dz } else { (height + dz + self.st.z_nudge).max(self.cfg.z.soft_min) };
                    self.target = Some(([p[0], p[1], z], feed))
                }
                Op::ZAtLeast { height, feed } => {
                    let dz = if prog.homing { 0.0 } else if follow { map_dz(&self.run_map, p[0], p[1]) } else { sim_plate_dz(self.sim_sheet, self.sim_plate, p[0], p[1]) };
                    let z = (height + dz + if prog.homing { 0.0 } else { self.st.z_nudge }).max(self.cfg.z.soft_min);
                    if p[2] < z - 1e-6 {
                        self.target = Some(([p[0], p[1], z], feed))
                    }
                }
                Op::SetVar { n, on } => {
                    if let Some(v) = self.st.vars.get_mut(n) {
                        *v = on;
                    }
                    let name = self.cfg.vars.get(n).map_or(format!("Flag {}", n + 1), |v| v.name.clone());
                    log_line(&mut self.st.log, format!("{name}: {} (macro step)", if on { "ON" } else { "OFF" }));
                }
                Op::ZTop { feed } => self.target = Some(([p[0], p[1], self.cfg.z.soft_max], feed)),
                Op::Park { x, y, z } => {
                    // Z first; the op runs again for X/Y once Z is there.
                    let zt = z.unwrap_or(self.cfg.z.soft_max);
                    if (p[2] - zt).abs() > 1e-6 {
                        prog.idx -= 1;
                        self.target = Some(([p[0], p[1], zt], self.cfg.z.max_speed));
                    } else if x.is_some() || y.is_some() {
                        self.target = Some(([x.unwrap_or(p[0]), y.unwrap_or(p[1]), p[2]], self.cfg.x.max_speed));
                    }
                }
                Op::Cut { to, feed, thc } => {
                    // Speed allowed at the end: the corner into the next cut.
                    let next = prog.ops[prog.idx..].iter().find(|o| !matches!(o, Op::PathStart { .. }));
                    let v_end = match next {
                        Some(&Op::Cut { to: n, feed: f2, .. }) => {
                            let (ax, ay, bx, by) = (to.x - p[0], to.y - p[1], n.x - to.x, n.y - to.y);
                            let (la, lb) = (ax.hypot(ay), bx.hypot(by));
                            let cos = if la < 1e-9 || lb < 1e-9 { 1.0 } else { (ax * bx + ay * by) / (la * lb) };
                            let straight = self.cfg.corner_full_speed_deg.clamp(0.0, 179.0).to_radians().cos();
                            mp_device::plan::corner_factor(cos, self.cfg.corner_slowdown, straight) * feed.min(f2) / 60.0
                        }
                        _ => 0.0,
                    };
                    // Height map: short pieces, Z moved by the plate's rise.
                    let (mut q, mut v_end) = (to, v_end);
                    if follow && !prog.homing {
                        let len = (to.x - p[0]).hypot(to.y - p[1]);
                        let piece = mp_core::heightmap::MAP_PIECE_MM;
                        if len > piece + 1e-6 {
                            q = mp_core::Point::new(p[0] + (to.x - p[0]) * piece / len, p[1] + (to.y - p[1]) * piece / len);
                            v_end = feed / 60.0;
                            prog.idx -= 1;
                        }
                    }
                    let z = if follow && !prog.homing {
                        (p[2] + map_dz(&self.run_map, q.x, q.y) - map_dz(&self.run_map, p[0], p[1])).max(self.cfg.z.soft_min)
                    } else {
                        p[2]
                    };
                    self.sim_cut = Some(SimCut { feed: feed / 60.0, thc: thc && !prog.homing, v_end });
                    self.target = Some(([q.x, q.y, z], feed))
                }
                Op::ProbeMaterial => {
                    // The simulated plate is where the job said (plus the
                    // hills of the uneven plate): stop on it.
                    let plate = self.sim_work_z + sim_plate_dz(self.sim_sheet, self.sim_plate, p[0], p[1]) + self.sim_sheet.probe_noise(self.st.probe_seq);
                    // Below the lowest Z (top of the slats): no plate there.
                    if plate < self.cfg.z.soft_min - 1e-6 && !prog.homing {
                        prog.idx -= 1;
                        self.paused = true;
                        self.st.run = RunState::Paused;
                        log_line(&mut self.st.log, "Material probe failed: reached the slats – job paused".into());
                        self.st.notice = ("Probe reached the slats".into(), format!("No plate found at X {:.0} Y {:.0} before the lowest Z (top of the slats). Paused: check the sheet is there and Lowest Z is right, then Resume to probe again, or Stop.", p[0], p[1]));
                        self.st.notice_seq += 1;
                        return false;
                    }
                    self.st.probe_z = plate;
                    self.st.probe_seq += 1;
                    self.st.probe_pts.push([p[0], p[1], plate]);
                    self.target = Some(([p[0], p[1], plate], self.cfg.sensing.detection_speed))
                }
                Op::SkipUnless { src, on, skip } => {
                    let is = match src {
                        InSrc::Controller(i) => self.st.sim_inputs & (1u8.checked_shl(i as u32).unwrap_or(0)) != 0,
                        InSrc::Expander(n) => self.st.exp.input(n),
                        InSrc::Var(n) => self.st.vars.get(n as usize).copied().unwrap_or(false),
                    };
                    if is != on {
                        prog.idx = (prog.idx + skip).min(prog.ops.len());
                    }
                }
                Op::Skip(n) => prog.idx = (prog.idx + n).min(prog.ops.len()),
                Op::Halt { stop: true } => {
                    log_line(&mut self.st.log, "Stopped by a macro step".into());
                    prog.idx = prog.ops.len();
                }
                Op::Halt { stop: false } => {
                    self.paused = true;
                    self.st.torch = false;
                    self.st.run = RunState::Paused;
                    log_line(&mut self.st.log, "Paused by a macro step – Resume carries on".into());
                    return false;
                }
                Op::Warn(i) => {
                    if let Some(w) = self.cfg.warnings.get(i) {
                        self.st.warn_idx = i;
                        self.st.warn_seq += 1;
                        let t = w.title.clone();
                        log_line(&mut self.st.log, format!("Warning: {t}"));
                    }
                }
                Op::TorchOn { wait_arc_ok } => {
                    self.st.torch = true;
                    self.thc_target = self.thc_preset_v;
                    self.thc_offset = 0.0;
                    self.sim_arc_t = 0.0;
                    if wait_arc_ok {
                        prog.wait_until = Some(Instant::now() + Duration::from_secs_f64(0.15 / fast));
                    }
                }
                Op::TorchOff => self.st.torch = false,
                Op::Dwell { ms } => {
                    prog.wait_until = Some(Instant::now() + Duration::from_secs_f64(ms as f64 / 1000.0 / fast))
                }
                Op::Output { n, on } => match n {
                    1 => {
                        self.st.out1 = on;
                        if !self.cfg.thc.torch_via_rs485() {
                            self.st.torch = on;
                        }
                    }
                    _ => self.st.out2 = on,
                },
                Op::ExpOutput { n, on } => {
                    if (1..=32).contains(&n) {
                        let bit = 1u32 << (n - 1);
                        self.exp_manual = if on { self.exp_manual | bit } else { self.exp_manual & !bit };
                        self.exp_by_ops = if on { self.exp_by_ops | bit } else { self.exp_by_ops & !bit };
                    }
                }
                Op::ExpWait { n, on, timeout_ms } => {
                    if self.st.exp.input(n) != on {
                        let t = Duration::from_secs_f64(timeout_ms as f64 / 1000.0);
                        self.sim_exp_wait = Some((n, on, Instant::now() + t, prog.idx - 1));
                    }
                }
                Op::PathStart { index } => self.sim_path = index,
            }
        }
        if self.target.is_none() && prog.wait_until.is_none() && self.sim_exp_wait.is_none() && prog.idx >= prog.ops.len() {
            let homing = prog.homing;
            let t = prog.started.elapsed();
            let label = prog.label.clone();
            self.program = None;
            self.st.run = RunState::Idle;
            self.st.torch = false;
            if homing {
                self.st.homed_axes = self.sim_home_axes;
                self.st.homed = self.st.homed_axes.iter().all(|&h| h);
                self.st.home_done = self.sim_home_axes;
                self.st.home_seq += 1;
                self.log("Homed");
            } else {
                self.st.op_index = self.st.op_total;
                self.log(format!("{label} finished in {}", fmt_dur(t)));
                self.schedule_air_off();
                if label.starts_with("Job") {
                    self.exp_finished_until = Some(Instant::now() + Duration::from_secs(3)); self.rule_finished = true;
                }
            }
            return false;
        }
        true
    }

    fn clamp_limits(&mut self) {
        let c = &self.cfg;
        let z = &mut self.st.pos[2];
        *z = z.clamp(c.z.soft_min - 50.0, c.z.soft_max);
        // Measuring the travel goes past the soft limits onto the switches.
        if c.soft_limits && self.measure.is_none() {
            if self.st.homed_axes[0] {
                self.st.pos[0] = self.st.pos[0].clamp(c.x.soft_min, c.x.soft_max);
            }
            if self.st.homed_axes[1] {
                self.st.pos[1] = self.st.pos[1].clamp(c.y.soft_min, c.y.soft_max);
            }
        }
    }

    /// Far end of a continuous jog in direction `dir`: the soft limit when
    /// soft limits are on, otherwise 2 m away (Z: its travel limits).
    fn start_hw_job(&mut self, orig: Vec<Op>, start_at: usize, work_z: f64, label: String) {
        // Starting part-way: outputs that would be on by then go on first.
        let (ops, map) = if start_at > 0 { resume_ops(&orig, start_at) } else { (orig.clone(), (0..orig.len()).collect()) };
        let mut job = HwJob::new(label, orig, ops, map, work_z);
        job.zmap = self.run_map.clone();
        self.setup_fw_thc();
        let d = self.hw.as_mut().unwrap();
        d.set_tracked_position(self.st.pos);
        compile_chunk(d, &mut job, self.st.pos);
        if let Err(e) = d.send(Command::Resume) {
            self.log(format!("Job failed: {e}"));
            self.st.run = RunState::Idle;
            return;
        }
        if job.cmds.len() > 1000 {
            self.log(format!("Streaming {} controller commands", job.cmds.len()));
        }
        self.hw_job = Some(job);
    }

    /// Continue a paused job from the command that was interrupted. Moves are
    /// absolute, so re-sending it finishes the rest of that segment; if the
    /// torch was cutting there, re-pierce first.
    fn resume_hw_job(&mut self) {
        let Some(job) = &mut self.hw_job else { return };
        let Some(t) = job.paused_at else { return };
        let (ops, map) = resume_ops(&job.orig, t);
        job.ops = ops;
        job.map = map;
        job.next_op = 0;
        job.exp_wait = None;
        job.dwell_until = None;
        let d = self.hw.as_mut().unwrap();
        d.set_tracked_position(self.st.pos);
        compile_chunk(d, job, self.st.pos);
        // A stop switched the controller's THC off: on again.
        if d.fw_thc {
            let _ = d.load_fw_thc(self.thc_preset_v);
        }
        if let Err(e) = d.send(Command::Resume) {
            self.log(format!("Resume failed: {e}"));
            return;
        }
        job.paused = false;
        job.paused_at = None;
        job.still = 0;
        self.st.run = RunState::Running;
        self.paused_outs = (vec![], 0);
        self.log(format!("Resumed at operation {}", t + 1));
    }

    /// Controller THC for the job about to start: on when chosen, THC is on
    /// and a target voltage is set; else off (and why, in the log).
    fn setup_fw_thc(&mut self) {
        let Some(d) = self.hw.as_mut() else { return };
        let t = &self.cfg.thc;
        let want = t.mode == mp_core::config::ThcMode::Controller && t.interface_enabled && t.enabled;
        d.fw_thc = false;
        if !want {
            return;
        }
        let why = if let Some(w) = t.controller_thc_blocked(self.cfg.homing.dual_y) {
            Some(w.to_string())
        } else if self.thc_preset_v <= 0.0 {
            Some("set a target voltage (the controller can't take it from the arc)".to_string())
        } else {
            match d.load_fw_thc(self.thc_preset_v) {
                Ok(()) => None,
                Err(e) => Some(e.to_string()),
            }
        };
        match why {
            None => {
                d.fw_thc = true;
                self.thc_target = self.thc_preset_v;
                self.log(format!("Controller THC on: {:.0} V", self.thc_preset_v));
            }
            Some(w) => self.log(format!("Controller THC off for this job: {w}")),
        }
    }

    /// Z step counter 0 at the lowest Z (Z soft limit min), so the
    /// controller's own THC can never drive the torch below it.
    fn renumber_z(&mut self) {
        let floor = self.cfg.z.soft_min;
        let Some(d) = self.hw.as_mut() else { return };
        match d.renumber_z(floor) {
            Ok(()) => {}
            Err(e) => self.log(format!("Could not renumber the Z count: {e}")),
        }
    }

    fn finish_job(&mut self, msg: String) {
        if let Some(d) = self.hw.as_mut() {
            if std::mem::take(&mut d.fw_thc) {
                let _ = d.load_arc_scale();
            }
        }
        self.hw_job = None;
        self.st.run = RunState::Idle;
        self.st.torch = false;
        self.st.probing = false;
        self.log(msg);
        self.schedule_air_off();
    }
}

impl Worker {
    /// Real controller: poll, stream the job, track pause/stop/finish.
    /// Returns true while busy.
    fn tick_hw(&mut self) -> bool {
        let Some(d) = &mut self.hw else { return false };
        d.z_homed = self.st.homed_axes[2];
        let st = match d.position_mm() {
            Ok((mm, st)) => {
                if self.hw_job.is_none() && self.jog.is_none() && self.osc.is_none() {
                    d.set_tracked_position(mm);
                }
                self.st.pos = mm;
                // Speed readout: from how far it went in the last ~0.15 s.
                let now = Instant::now();
                match self.feed_probe {
                    Some((t0, p0)) if now.duration_since(t0).as_secs_f64() >= 0.15 => {
                        let dt = now.duration_since(t0).as_secs_f64();
                        let dist = ((mm[0] - p0[0]).powi(2) + (mm[1] - p0[1]).powi(2) + (mm[2] - p0[2]).powi(2)).sqrt();
                        let v = dist / dt * 60.0;
                        self.st.feed = if v < 1.0 { 0.0 } else { self.st.feed * 0.4 + v * 0.6 };
                        self.feed_probe = Some((now, mm));
                    }
                    None => self.feed_probe = Some((now, mm)),
                    _ => {}
                }
                self.st.queue = st.queued;
                self.st.steps = st.steps;
                self.st.origin = d.origin;
                self.st.event = st.event;
                self.st.stats = d.link.stats;
                st
            }
            Err(e) => {
                self.hw = None;
                self.hw_job = None;
                self.hw_jog = None;
                self.hw_home = None;
                self.osc = None;
                self.jog = None;
                self.st.diag = None;
                self.st.estop_input = false;
                self.st.probing = false;
                self.st.backlash = None;
                self.st.run = RunState::Idle;
                self.st.link = Link::Error(e.to_string());
                self.log(format!("Connection lost: {e} – simulation mode"));
                self.estop_to_sim();
                return false;
            }
        };

        // Inputs / flags: every tick while a switch is watched or the
        // controller brakes, ~30 Hz while moving, else ~10 Hz.
        let probing = self.hw_job.as_ref().is_some_and(|j| j.probe.is_some());
        // (z_down_moving() spelled out: `d` borrows self.hw.)
        let z_down = self.jog.is_some_and(|(dir, _)| dir[2] < 0.0)
            || (self.z_down_goto && self.program.is_none() && self.hw_job.is_none() && self.st.run == RunState::Jogging);
        // THC needs the arc voltage of every poll.
        let thc_live = self.hw_job.as_ref().is_some_and(|j| j.thc_live);
        let every_tick = self.hw_home.is_some() || probing || self.hw_braking || z_down || thc_live;
        let moving = self.program.is_some()
            || self.hw_job.is_some()
            || self.osc.is_some()
            || self.jog.is_some()
            || self.target.is_some();
        let mut fresh = None;
        if every_tick || Instant::now() >= self.diag_at {
            self.diag_at = Instant::now() + Duration::from_millis(if moving { 30 } else { 100 });
            match d.diagnostics() {
                Ok(g) => {
                    // Debug: forced inputs read as closed.
                    let g = if self.st.forced_in != 0 && g.params_loaded() { Diag { flags: g.flags | self.st.forced_in as u32, ..g } } else { g };
                    // RS485 enabled but silent: the firmware keeps braking.
                    let was_ok = self.st.diag.is_some_and(|o| o.rs485_ok());
                    if self.cfg.thc.interface_enabled && was_ok && !g.rs485_ok() {
                        log_line(&mut self.st.log, "RS485 plasma interface not answering – the controller brakes all motion".into());
                    }
                    // The output latches, so the torch view follows the
                    // queued torch on/off commands of a running job.
                    self.st.torch = if self.cfg.thc.torch_via_rs485() { g.plasma_start() } else { g.output(1) };
                    self.st.out1 = g.output(1);
                    self.st.out2 = g.output(2);
                    self.st.diag = Some(g);
                    fresh = Some(g);
                }
                Err(_) => self.st.diag = None,
            }
        }
        if let Some(g) = fresh {
            // The controller restarted (power cut): it forgot our parameter
            // set and stops updating its inputs until it gets it again.
            if !g.params_loaded() && self.restart_at.is_none_or(|t| Instant::now() >= t) {
                self.restart_at = Some(Instant::now() + Duration::from_secs(3));
                self.controller_restarted();
                return true;
            }
            self.check_inputs(g);
        }
        self.save_position(st.steps);
        let braking = self.st.diag.is_some_and(|g| g.braking());
        let Some(d) = self.hw.as_mut() else { return false };

        if let Some(h) = &mut self.hw_home {
            let res = match self.st.diag {
                Some(g) => h.tick(d, &st, &g),
                None => Tick::Failed("could not read the inputs".into()),
            };
            for l in h.log.drain(..) {
                log_line(&mut self.st.log, l);
            }
            let axes = h.axes;
            match res {
                Tick::Busy => return true,
                Tick::Done { origin } => {
                    d.origin = origin;
                    let mm = d.kin().mm(st.steps);
                    d.set_tracked_position(mm);
                    self.st.pos = mm;
                    for i in 0..3 {
                        self.st.homed_axes[i] |= axes[i];
                    }
                    self.st.home_done = axes;
                    self.st.home_seq += 1;
                    self.st.homed = self.st.homed_axes.iter().all(|&h| h);
                    self.st.run = RunState::Idle;
                    self.hw_home = None;
                    let names: String = ["X", "Y", "Z"].iter().zip(axes).filter(|(_, h)| *h).map(|(n, _)| *n).collect();
                    log_line(&mut self.st.log, format!("Homed {names}: now at X {:.2} Y {:.2} Z {:.2}", mm[0], mm[1], mm[2]));
                    if axes[2] {
                        self.renumber_z();
                    }
                }
                Tick::Failed(e) => {
                    let _ = d.smooth_stop();
                    self.hw_home = None;
                    self.hw_braking = true;
                    self.brake_still = 0;
                    self.st.run = RunState::Idle;
                    log_line(&mut self.st.log, format!("Homing failed: {e}"));
                    self.st.notice = ("Homing failed".into(), format!("{e}. The machine is not homed."));
                    self.st.notice_seq += 1;
                }
            }
            return true;
        }

        // Diagnostic: an axis that is not part of the jog must keep its step
        // counter (PlasmLogic sends it its current position). A change means real
        // pulses on that axis, not just its LEDs.
        if let Some((start, dir)) = self.jog_watch {
            let slave = self.cfg.homing.dual_y;
            for (i, name) in ["X", "Y", "Z", "A"].iter().enumerate() {
                let idle = if i < 3 { dir[i] == 0.0 } else { !slave };
                if idle && st.steps[i] != start[i] {
                    let moving: Vec<&str> = (0..3).filter(|&a| dir[a] != 0.0).map(|a| ["X", "Y", "Z"][a]).collect();
                    log_line(
                        &mut self.st.log,
                        format!("Jog check: {name} counter moved {} steps during a {} jog", st.steps[i] - start[i], moving.join("")),
                    );
                    self.jog_watch = None;
                    break;
                }
            }
        }

        // Coming to rest after a stop, a jog release or a single move. The
        // firmware drops queued moves until braking has ended, which can be a
        // little after the counters stop.
        if self.hw_braking && self.hw_job.is_none() {
            let still = st.queued == 0 && st.steps == self.last_steps_seen;
            let rest = still && !braking;
            self.brake_still = if rest { self.brake_still + 1 } else { 0 };
            // At rest but the braking flag stays set (a stop whose queue ran
            // dry): ~0.3 s of that counts as stopped.
            self.brake_stuck = if still && braking { self.brake_stuck + 1 } else { 0 };
            self.last_steps_seen = st.steps;
            if self.brake_still >= 3 || self.brake_stuck >= 40 {
                if self.brake_stuck >= 40 {
                    if let Err(e) = d.send(Command::Resume) {
                        log_line(&mut self.st.log, format!("Resume failed: {e}"));
                    }
                }
                self.brake_still = 0;
                self.brake_stuck = 0;
                self.hw_braking = false;
                self.z_down_goto = false;
                self.jog_watch = None;
                // Go-to finished: where the counters say it is vs. where it
                // was sent. Equal but the torch is off on the table = the
                // machine lost steps or "Travel per motor rev" is off.
                if let Some(t) = self.goto_check.take() {
                    let p = self.st.pos;
                    let off = ((p[0] - t[0]).powi(2) + (p[1] - t[1]).powi(2)).sqrt();
                    log_line(
                        &mut self.st.log,
                        if off < 0.05 {
                            format!("Arrived at X {:.2} Y {:.2} (step counters exactly on target)", p[0], p[1])
                        } else {
                            format!("Arrived at X {:.2} Y {:.2}, {off:.2} mm from the target X {:.2} Y {:.2}", p[0], p[1], t[0], t[1])
                        },
                    );
                }
                if self.jog.is_none() && self.st.run == RunState::Jogging {
                    self.st.run = RunState::Idle;
                }
                self.run_deferred();
            }
            return true;
        }
        self.last_steps_seen = st.steps;

        // Backlash test: keep the next leg queued behind the running one.
        if let Some(o) = &mut self.osc {
            if st.queued == 0 {
                let t = if o.to_b { o.b } else { o.a };
                if !o.to_b {
                    o.cycles += 1;
                }
                o.to_b = !o.to_b;
                self.st.backlash = Some((o.axis, o.cycles));
                if let Err(e) = d.move_planned(t, o.feed) {
                    log_line(&mut self.st.log, format!("Backlash test failed: {e}"));
                    self.handle(Cmd::Stop);
                }
            }
            return true;
        }

        // Keep a held jog a few short pieces (~0.15 s) ahead of the machine:
        // a new aim (stick, second key) shows within that, and a release
        // has little to run off.
        if let (Some(mut j), Some((dir, feed))) = (self.hw_jog, self.jog) {
            // Z down: less queued, so material detect stops it within ~0.1 s
            // of travel (the queue just runs out, no 0xC8).
            let ahead = if dir[2] < 0.0 || j.v[2] < 0.0 { 2 } else { 3 };
            let (lo, hi) = jog_bounds(&self.cfg, self.st.homed_axes, self.measure.is_some());
            match jog_fill(d, &self.cfg, &mut j, jog_want(dir, feed), lo, hi, ahead, st.queued) {
                Ok(()) => self.hw_jog = Some(j),
                Err(e) => {
                    log_line(&mut self.st.log, format!("Jog failed: {e}"));
                    self.hw_jog = None;
                    return true;
                }
            }
        }

        let Some(job) = &mut self.hw_job else { return self.jog.is_some() };
        self.st.elapsed = job.started.elapsed();
        let moving = st.steps != job.last_steps;
        job.last_steps = st.steps;
        job.still = if !moving && st.queued == 0 { job.still + 1 } else { 0 };

        if job.paused {
            return false;
        }

        // Material probe between two chunks.
        if let Some(h) = &mut job.probe {
            let res = match self.st.diag {
                Some(g) => h.tick(d, &st, &g),
                None => Tick::Failed("could not read the inputs".into()),
            };
            for l in h.log.drain(..) {
                log_line(&mut self.st.log, l);
            }
            let found = h.probe_z();
            match res {
                Tick::Busy => return true,
                Tick::Done { .. } if found.is_some() => {
                    job.probe = None;
                    self.st.probing = false;
                    let mut s = st.steps;
                    s[2] = found.unwrap();
                    let sense = &self.cfg.sensing;
                    use mp_core::heightmap::MapSense;
                    let corr = match self.map_sense {
                        Some(MapSense::External) => sense.ext_offset,
                        Some(MapSense::Floating) => sense.switch_correction,
                        Some(_) => sense.ohmic_correction,
                        None if sense.floating_switch => sense.switch_correction,
                        None => sense.ohmic_correction,
                    };
                    self.map_retries = self.cfg.height_map.retries;
                    let at = d.kin().mm(s);
                    let plate = at[2] + corr;
                    job.z_shift = plate - job.work_z;
                    // Height map: its shape stays, anchored on this plate.
                    if let Some((m, r)) = &mut job.zmap {
                        *r = m.at(at[0], at[1]);
                    }
                    self.st.probe_z = plate;
                    self.st.probe_seq += 1;
                    self.st.probe_pts.push([at[0], at[1], plate]);
                    log_line(&mut self.st.log, format!("Plate found {:+.2} mm from work Z 0", job.z_shift));
                    job.next_op += 1;
                    d.set_tracked_position(self.st.pos);
                    compile_chunk(d, job, self.st.pos);
                    job.still = 0;
                    if let Err(e) = d.send(Command::Resume) {
                        let _ = d.halt();
                        let msg = format!("Job failed: {e}");
                        self.finish_job(msg);
                        return false;
                    }
                    return true;
                }
                Tick::Done { .. } | Tick::Failed(_) => {
                    let e = match res {
                        Tick::Failed(e) => e,
                        _ => "no switch position recorded".into(),
                    };
                    job.probe = None;
                    // Height map: try the touch again first (not at the slats).
                    let p = self.st.pos;
                    if self.map_sense.is_some() && self.map_retries > 0 && p[2] > self.cfg.z.soft_min + 0.5 {
                        self.map_retries -= 1;
                        log_line(&mut self.st.log, format!("Touch failed ({e}): trying again"));
                        let depth = (self.cfg.sensing.detection_height + 5.0).min((p[2] - self.cfg.z.soft_min).max(0.5));
                        let input = touch_input(&self.cfg, self.map_sense);
                        let touches = probe_touches(&self.cfg, self.map_sense);
                        job.probe = Some(Homing::probe(&self.cfg, &d.kin(), p[2], p[2], depth, input, touches));
                        return true;
                    }
                    self.st.probing = false;
                    let _ = d.halt();
                    job.pausing = true;
                    job.still = 0;
                    job.paused_at = job.map.get(job.next_op).copied();
                    self.st.run = RunState::Paused;
                    log_line(&mut self.st.log, format!("Material probe failed: {e} – job paused"));
                    // Stopped at the lowest Z: it went down to the slats.
                    let p = self.st.pos;
                    self.st.notice = if p[2] <= self.cfg.z.soft_min + 0.5 {
                        ("Probe reached the slats".into(), format!("No plate found at X {:.0} Y {:.0} before the lowest Z (top of the slats). Paused: check the sheet is there and Lowest Z is right, then Resume to probe again, or Stop.", p[0], p[1]))
                    } else {
                        let title = if e.starts_with("Touches differ") { "Probe touches don't agree" } else { "Material probe failed" };
                        (title.into(), format!("{e} at X {:.0} Y {:.0}. Paused: check the plate and floating head, then Resume to probe again, or Stop.", p[0], p[1]))
                    };
                    self.st.notice_seq += 1;
                    return true;
                }
            }
        }

        if job.pausing {
            // The queue is flushed once braking ends; until then keep tracking
            // which command is running.
            if st.queued > 0 {
                job.executing = (job.sent - st.queued as usize).saturating_sub(1);
            }
            // At rest with nothing queued but the braking flag stuck (seen
            // after a controlled stop whose queue ran dry): don't wait for
            // ever, ~1 s at rest is braked enough.
            job.brake_rest = if braking && job.still >= 4 { job.brake_rest + 1 } else { 0 };
            if job.brake_rest == 40 {
                log_line(&mut self.st.log, "Controller still flags braking at rest – carrying on".into());
            }
            if job.still >= 4 && (!braking || job.brake_rest >= 40) {
                job.brake_rest = 0;
                job.pausing = false;
                job.paused = true;
                if job.paused_at.is_none() {
                    job.executing = pick_resume_cmd(&job.cmds, job.executing, &d.kin(), self.st.pos);
                    job.paused_at = job.orig_of(job.executing).or_else(|| job.map.get(job.next_op.min(job.map.len().saturating_sub(1))).copied());
                }
                if std::mem::take(&mut job.restart_pending) {
                    if self.restart_hw_job() {
                        return true;
                    }
                    let Some(job) = &mut self.hw_job else { return true };
                    let op = job.paused_at.map(|t| t + 1).unwrap_or(0);
                    log_line(&mut self.st.log, format!("Paused at operation {op} – press Resume to continue"));
                    return true;
                }
                let op = job.paused_at.map(|t| t + 1).unwrap_or(0);
                log_line(&mut self.st.log, format!("Paused at operation {op} – press Resume to continue"));
            }
            return true;
        }

        // Stream what the controller's queue takes, for at most
        // STREAM_BUDGET per tick: each command is a USB round trip (~2–3 ms),
        // and a long first burst would freeze the position readout.
        // Plasma Interface torch: hold the stream until the arc is there.
        // No arc came: the torch is off for a moment, then fires again.
        if let Some(t) = job.arc_retry_at {
            if Instant::now() < t {
                return true;
            }
            job.arc_retry_at = None;
            if let Err(e) = d.send(Command::PlasmaStart { on: true }) {
                let _ = d.halt();
                self.finish_job(format!("Job failed: {e}"));
                return false;
            }
            self.st.torch = true;
            job.arc_wait = Some(Instant::now());
            return true;
        }
        if let Some(t) = job.arc_wait {
            let arc = self.st.diag.is_some_and(|g| g.arc_on_rs485());
            if arc {
                job.arc_wait = None;
                job.arc_tries = 0;
            } else if t.elapsed() > ARC_TIMEOUT && self.cfg.thc.arc_auto_restart && job.arc_tries < self.cfg.thc.start_retries {
                job.arc_tries += 1;
                job.arc_wait = None;
                let _ = d.send(Command::PlasmaStart { on: false });
                self.st.torch = false;
                let wait = Duration::from_millis(self.cfg.thc.restart_delay_ms.max(500) as u64);
                job.arc_retry_at = Some(Instant::now() + wait);
                log_line(
                    &mut self.st.log,
                    format!("No arc within {:.0} s – firing again (try {} of {})", ARC_TIMEOUT.as_secs_f64(), job.arc_tries + 1, self.cfg.thc.start_retries + 1),
                );
                return true;
            } else if t.elapsed() > ARC_TIMEOUT {
                job.arc_tries = 0;
                job.arc_wait = None;
                let _ = d.halt();
                job.pausing = true;
                job.still = 0;
                self.st.torch = false;
                self.st.run = RunState::Paused;
                log_line(&mut self.st.log, format!("No arc within {:.0} s – job paused (check air, ground clamp, consumables), Resume to try again", ARC_TIMEOUT.as_secs_f64()));
                self.notice(
                    "No arc",
                    "Torch fired, no arc. Job paused. Check air, ground clamp and consumables, then Resume.",
                );
                return true;
            } else {
                return true;
            }
        }
        // Torch height control on the controller: the host reads the arc
        // voltage every poll and moves a Z correction, which goes onto each
        // short piece of the cut as it is queued (the queue is kept short
        // during those cuts, so a correction reaches the torch quickly).
        let fw_thc = d.fw_thc;
        let thc_on = self.cfg.thc.interface_enabled && self.cfg.thc.enabled && !fw_thc;
        let exec_now = job.sent.saturating_sub(st.queued as usize).saturating_sub(1);
        let exec_cut = job.cmds.get(exec_now).and_then(|c| job.ops.get(c.1)).and_then(|o| match *o {
            Op::Cut { feed, thc, .. } => Some((feed, thc)),
            _ => None,
        });
        let now = Instant::now();
        let mut dt_ctrl = 0.0;
        match job.thc_prev {
            Some((t, p0)) => {
                let dt = now.duration_since(t).as_secs_f64();
                if dt > 0.004 {
                    let v = (self.st.pos[0] - p0[0]).hypot(self.st.pos[1] - p0[1]) / dt;
                    job.thc_speed += (v - job.thc_speed) * (dt / 0.08).min(1.0);
                    job.thc_prev = Some((now, self.st.pos));
                    dt_ctrl = dt.min(0.1);
                }
            }
            None => job.thc_prev = Some((now, self.st.pos)),
        }
        let live = thc_on && self.st.torch && !braking && matches!(exec_cut, Some((_, true)));
        if live {
            use crate::thc::{self, ThcState, ThcView};
            let feed = exec_cut.map_or(1.0, |c| c.0).max(1.0);
            if job.thc_since.is_none() {
                job.thc_since = Some(now);
                self.thc_target = self.thc_preset_v;
                self.thc_offset = 0.0;
            }
            let ratio = (job.thc_speed / (feed / 60.0)).clamp(0.0, 1.5);
            let volts = self.st.diag.filter(|g| g.rs485_ok() && g.arc_raw != 999).map(|g| g.arc_raw as f64);
            let mut view = ThcView { volts: volts.unwrap_or(0.0), plate_z: f64::NAN, height: f64::NAN, speed_ratio: ratio, ..Default::default() };
            view.state = match volts {
                None => ThcState::OutOfWindow,
                Some(_) if job.thc_since.is_some_and(|t| t.elapsed().as_secs_f64() < thc::THC_DELAY_S) => ThcState::Waiting,
                Some(v) => {
                    if self.thc_target <= 0.0 && arc_present(v as i32) {
                        self.thc_target = v.round();
                        self.st.thc_learned = (self.thc_target, self.st.thc_learned.1 + 1);
                        log_line(&mut self.st.log, format!("THC target taken from the arc: {:.0} V", self.thc_target));
                    }
                    let (vz, s) = thc::control(&self.cfg.thc, v, self.thc_target, ratio);
                    self.thc_offset = (self.thc_offset + vz * dt_ctrl).clamp(-THC_RANGE_MM, THC_RANGE_MM);
                    s
                }
            };
            view.target = self.thc_target;
            view.offset = self.thc_offset;
            self.st.thc = Some(view);
        } else if exec_cut.is_none() {
            job.thc_since = None;
            if thc_on {
                let volts = self.st.diag.filter(|g| self.st.torch && g.rs485_ok() && g.arc_raw != 999).map_or(0.0, |g| g.arc_raw as f64);
                let v = crate::thc::ThcView { volts, target: self.thc_target, offset: self.thc_offset, plate_z: f64::NAN, height: f64::NAN, ..Default::default() };
                self.st.thc = Some(v);
            }
        }
        job.thc_live = live;

        // Controller THC: show the voltage, and pause if Z has gone too far
        // from the cut height (a wrong voltage reading can dive the torch).
        if fw_thc && self.st.torch {
            let volts = self.st.diag.filter(|g| g.rs485_ok() && g.arc_raw != 999).map_or(0.0, |g| g.arc_raw as f64);
            let kin = d.kin();
            let prog = job.cmds[..exec_now.min(job.cmds.len())].iter().rev().find_map(|(c, _)| match *c {
                Command::MoveTo { steps, .. } => Some(kin.mm(steps)[2]),
                _ => None,
            });
            let dz = prog.map(|pz| self.st.pos[2] - pz);
            self.st.thc = Some(crate::thc::ThcView { volts, target: self.thc_target, offset: dz.unwrap_or(0.0), plate_z: f64::NAN, height: f64::NAN, ..Default::default() });
            let cutting = matches!(exec_cut, Some((_, true)));
            if let (true, false, Some(dz)) = (cutting, braking, dz) {
                if dz < -self.cfg.thc.guard_below_mm || dz > self.cfg.thc.guard_above_mm {
                    let _ = d.halt();
                    job.pausing = true;
                    job.still = 0;
                    self.st.torch = false;
                    self.st.run = RunState::Paused;
                    log_line(&mut self.st.log, format!("THC moved Z {dz:+.1} mm from the cut height – job paused"));
                    self.notice("THC stopped", "Height control moved the torch too far. Job paused. Check the arc voltage reading, then Resume.");
                    return true;
                }
            }
        }

        let kin = d.kin();
        let t0 = Instant::now();
        let mut queued = st.queued;
        while job.sent < job.cmds.len() && queued < QUEUE_HIGH_WATER - 40 && t0.elapsed() < STREAM_BUDGET {
            let (mut c, tag) = job.cmds[job.sent];
            // THC: the correction goes onto the cut's pieces; the run-on
            // after it keeps the last height. Anything else (Z moves, torch
            // off) is absolute again.
            let is_cut = matches!(job.ops.get(tag), Some(Op::Cut { .. }));
            let thc_cmd = thc_on && matches!(job.ops.get(tag), Some(Op::Cut { thc: true, .. }));
            let follow = thc_cmd || (is_cut && job.thc_z.is_some());
            if follow && queued >= THC_QUEUE {
                break;
            }
            // Z nudges: keep the queue short on cuts so one takes effect soon.
            if is_cut && self.cfg.run_z_step > 0.0 && queued >= NUDGE_QUEUE {
                break;
            }
            if !is_cut {
                // The next cut starts from its programmed height.
                job.thc_z = None;
                self.thc_offset = 0.0;
            }
            if let (true, Command::MoveTo { steps, speed }) = (follow, c) {
                let prev = job.cmds[..job.sent].iter().rev().find_map(|(c, _)| match *c {
                    Command::MoveTo { steps, .. } => Some(steps),
                    _ => None,
                });
                let off = if thc_cmd { Some(self.thc_offset) } else { None };
                let z = thc_piece_z(&kin, steps, prev, job.thc_z, off, (self.cfg.z.soft_min, self.cfg.z.soft_max));
                job.thc_z = Some(z);
                let mut s = steps;
                s[2] = z;
                c = Command::MoveTo { steps: s, speed };
            }
            if let (true, Command::MoveTo { steps, speed }) = (job.z_nudge != 0.0, c) {
                let mm = kin.mm(steps);
                let mut s = steps;
                s[2] = kin.steps([mm[0], mm[1], (mm[2] + job.z_nudge).clamp(self.cfg.z.soft_min, self.cfg.z.soft_max)])[2];
                c = Command::MoveTo { steps: s, speed };
            }
            // Immediate commands (Plasma Interface torch on/off) run at once,
            // so they wait until everything before them is done and the
            // machine stands still.
            let immediate = !c.is_queued();
            // Torch off doesn't wait for the machine to stand still: the
            // run-on past the end already covers the last move, and every
            // poll it stands there with the arc on blows the kerf out.
            let torch_off = c == (Command::PlasmaStart { on: false });
            if immediate && (queued > 0 || braking || (!torch_off && job.still < 2)) {
                break;
            }
            match d.send(c) {
                Ok(r) => {
                    queued = r.queued;
                    job.sent += 1;
                    if immediate {
                        if c == (Command::PlasmaStart { on: true }) {
                            self.st.torch = true;
                            if self.cfg.thc.wait_arc_ok {
                                job.arc_wait = Some(Instant::now());
                                break;
                            }
                        }
                        if c == (Command::PlasmaStart { on: false }) {
                            self.st.torch = false;
                        }
                        // Let `still` count again before the next immediate one.
                        job.still = 0;
                    }
                }
                Err(e) => {
                    let _ = d.halt();
                    let msg = format!("Job failed: {e}");
                    self.finish_job(msg);
                    return false;
                }
            }
        }
        job.executing = (job.sent - queued as usize).saturating_sub(1).min(job.cmds.len().saturating_sub(1));
        if let Some(i) = job.orig_of(job.executing) {
            self.st.op_index = i + 1;
        }

        let chunk_done = job.sent == job.cmds.len() && !braking;
        // The chunk ended at a host op (wait, expander): carry it out, then go
        // on. A wait starts as soon as the machine has stopped (one still poll).
        let need_still = if matches!(job.ops.get(job.next_op), Some(Op::Dwell { .. })) { 1 } else { 3 };
        if chunk_done && job.still >= need_still && job.next_op < job.ops.len() && !matches!(job.ops[job.next_op], Op::ProbeMaterial) {
            if let Some(&i) = job.map.get(job.next_op) {
                self.st.op_index = i + 1;
            }
            let go_on = match job.ops[job.next_op] {
                Op::Dwell { ms } => {
                    let until = *job.dwell_until.get_or_insert_with(|| Instant::now() + Duration::from_millis(ms as u64));
                    if Instant::now() >= until {
                        job.dwell_until = None;
                        true
                    } else {
                        false
                    }
                }
                Op::ExpOutput { n, on } => {
                    if (1..=32).contains(&n) {
                        let bit = 1u32 << (n - 1);
                        self.exp_manual = if on { self.exp_manual | bit } else { self.exp_manual & !bit };
                        self.exp_by_ops = if on { self.exp_by_ops | bit } else { self.exp_by_ops & !bit };
                    }
                    true
                }
                Op::ExpWait { n, on, timeout_ms } => {
                    let deadline = *job.exp_wait.get_or_insert_with(|| Instant::now() + Duration::from_millis(timeout_ms as u64));
                    if self.st.exp.input(n) == on {
                        job.exp_wait = None;
        job.dwell_until = None;
                        true
                    } else if Instant::now() >= deadline {
                        job.exp_wait = None;
        job.dwell_until = None;
                        job.paused = true;
                        job.paused_at = job.map.get(job.next_op).copied();
                        self.st.torch = false;
                        self.st.run = RunState::Paused;
                        let name = self.cfg.expander.in_name(n);
                        log_line(
                            &mut self.st.log,
                            format!("{name} did not turn {} in time – job paused, Resume waits again", if on { "on" } else { "off" }),
                        );
                        return true;
                    } else {
                        false
                    }
                }
                Op::SkipUnless { src, on, skip } => {
                    let is = match src {
                        InSrc::Controller(i) => self.st.diag.is_some_and(|g| g.params_loaded() && g.input(i as usize)),
                        InSrc::Expander(n) => self.st.exp.input(n),
                        InSrc::Var(n) => self.st.vars.get(n as usize).copied().unwrap_or(false),
                    };
                    if is != on {
                        job.next_op += skip;
                    }
                    true
                }
                Op::Skip(n) => {
                    job.next_op += n;
                    true
                }
                Op::Halt { stop: true } => {
                    self.finish_job("Stopped by a macro step".into());
                    return false;
                }
                Op::Halt { stop: false } => {
                    job.paused = true;
                    job.paused_at = Some(job.map.get(job.next_op + 1).copied().unwrap_or(job.orig.len()));
                    self.st.torch = false;
                    self.st.run = RunState::Paused;
                    log_line(&mut self.st.log, "Paused by a macro step – Resume carries on".into());
                    return true;
                }
                Op::Warn(i) => {
                    if let Some(w) = self.cfg.warnings.get(i) {
                        self.st.warn_idx = i;
                        self.st.warn_seq += 1;
                        let t = w.title.clone();
                        log_line(&mut self.st.log, format!("Warning: {t}"));
                    }
                    true
                }
                Op::SetVar { n, on } => {
                    if let Some(v) = self.st.vars.get_mut(n) {
                        *v = on;
                    }
                    let name = self.cfg.vars.get(n).map_or(format!("Flag {}", n + 1), |v| v.name.clone());
                    log_line(&mut self.st.log, format!("{name}: {} (macro step)", if on { "ON" } else { "OFF" }));
                    true
                }
                _ => true,
            };
            if go_on {
                job.next_op = (job.next_op + 1).min(job.ops.len());
                d.set_tracked_position(self.st.pos);
                compile_chunk(d, job, self.st.pos);
                job.still = 0;
                if let Err(e) = d.send(Command::Resume) {
                    let _ = d.halt();
                    let msg = format!("Job failed: {e}");
                    self.finish_job(msg);
                    return false;
                }
            }
            return true;
        }
        if chunk_done && job.still >= 3 && job.next_op < job.ops.len() {
            // The chunk ended at a material probe.
            let sense = &self.cfg.sensing;
            let expected = job.work_z + job.z_shift;
            // The search never goes below the lowest Z.
            let depth = (sense.detection_height + 25.0).min((self.st.pos[2] - self.cfg.z.soft_min).max(0.5));
            let input = touch_input(&self.cfg, self.map_sense);
            // Already "touching" up at the top: backing off it would drive Z
            // into the top of travel. Wiring / NC setting: stop and say so.
            if self.st.diag.is_some_and(|g| g.input(input)) && self.st.pos[2] > self.cfg.z.soft_max - 5.0 {
                let _ = d.halt();
                job.pausing = true;
                job.still = 0;
                job.paused_at = job.map.get(job.next_op).copied();
                self.st.run = RunState::Paused;
                log_line(&mut self.st.log, "Probe input already closed at the top – job paused".into());
                self.st.notice = ("Probe input already closed".into(), "The probe reads as touching before Z has come down. Check the probe wiring and its NC / NO setting (Settings → Electronics), then Resume or Stop.".into());
                self.st.notice_seq += 1;
                return true;
            }
            let touches = probe_touches(&self.cfg, self.map_sense);
            let h = Homing::probe(&self.cfg, &d.kin(), self.st.pos[2], expected + sense.detection_height, depth, input, touches);
            if let Some(&i) = job.map.get(job.next_op) {
                self.st.op_index = i + 1;
            }
            job.probe = Some(h);
            self.st.probing = true;
            log_line(&mut self.st.log, "Probing for the plate".into());
            return true;
        }
        if chunk_done && job.still >= 6 && job.next_op >= job.ops.len() {
            let t = job.started.elapsed();
            let label = job.label.clone();
            self.st.op_index = self.st.op_total;
            if label.starts_with("Job") {
                self.exp_finished_until = Some(Instant::now() + Duration::from_secs(3)); self.rule_finished = true;
            }
            self.finish_job(format!("{label} finished in {}", fmt_dur(t)));
            return false;
        }
        true
    }
}

impl HwJob {
    fn new(label: String, orig: Vec<Op>, ops: Vec<Op>, map: Vec<usize>, work_z: f64) -> Self {
        HwJob {
            label,
            orig,
            ops,
            map,
            next_op: 0,
            work_z,
            z_shift: 0.0,
            probe: None,
            cmds: vec![],
            sent: 0,
            started: Instant::now(),
            executing: 0,
            pausing: false,
            paused: false,
            paused_at: None,
            still: 0,
            last_steps: [i32::MIN; 4],
            arc_wait: None,
            exp_wait: None,
            restart_pending: false,
            brake_rest: 0,
            arc_tries: 0,
            arc_retry_at: None,
            dwell_until: None,
            thc_z: None,
            thc_since: None,
            thc_prev: None,
            thc_speed: 0.0,
            thc_live: false,
            zmap: None,
            z_nudge: 0.0,
        }
    }
}

/// Simulated plate top above work Z 0 at XY: the sheet's shape, plus the
/// hills of Uneven plate when that is on.
fn sim_plate_dz(sheet: crate::thc::SimSheet, uneven: bool, x: f64, y: f64) -> f64 {
    sheet.dz(x, y) + if uneven { crate::thc::plate_dz(x, y) } else { 0.0 }
}

/// Op `i`'s path keeps off the height map: a scribe / marker path (one that
/// never fires the torch) whose head is set not to follow it.
fn mark_op(ops: &[Op], i: usize, cfg: &MachineConfig) -> bool {
    let Some(s) = ops[..=i.min(ops.len().saturating_sub(1))].iter().rposition(|o| matches!(o, Op::PathStart { .. })) else { return false };
    let e = ops[s + 1..].iter().position(|o| matches!(o, Op::PathStart { .. })).map_or(ops.len(), |k| s + 1 + k);
    path_skips_map(&ops[s..e], cfg)
}

/// `mark_op` for every op.
fn mark_ops(ops: &[Op], cfg: &MachineConfig) -> Vec<bool> {
    let mut out = vec![false; ops.len()];
    let starts: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| matches!(o, Op::PathStart { .. })).map(|(i, _)| i).collect();
    for (w, &s) in starts.iter().enumerate() {
        let e = starts.get(w + 1).copied().unwrap_or(ops.len());
        let skip = path_skips_map(&ops[s..e], cfg);
        out[s..e].iter_mut().for_each(|v| *v = skip);
    }
    out
}

/// One path's ops: a mark (no torch) whose head doesn't follow the map. The
/// marker pen is told from the scriber by its output.
fn path_skips_map(path: &[Op], cfg: &MachineConfig) -> bool {
    if path.iter().any(|o| matches!(o, Op::TorchOn { .. })) {
        return false;
    }
    let pen = cfg.io.pen_output().is_some_and(|n| path.iter().any(|o| matches!(o, Op::Output { n: k, on: true } if *k == n)));
    let h = &cfg.height_map;
    if pen { !h.marker_follow } else { !h.scribe_follow }
}
/// Touches a probe makes: a height map run its setting, a cut's probe two
/// (the second-touch check) unless that is off.
fn probe_touches(cfg: &MachineConfig, map: Option<mp_core::heightmap::MapSense>) -> usize {
    if map.is_some() {
        cfg.height_map.touches.max(1)
    } else if cfg.sensing.retouch_lift > 0.0 {
        2
    } else {
        1
    }
}

/// Input a plate touch comes in on. Ohmic through the Plasma Interface
/// comes over RS485 (flags bit 11, 0x800; see docs/PROTOCOL.md), not on an
/// input pin. `map`: the height map's sensing during its probe run.
fn touch_input(cfg: &MachineConfig, map: Option<mp_core::heightmap::MapSense>) -> usize {
    use mp_core::heightmap::MapSense;
    let s = &cfg.sensing;
    let sense = match map {
        Some(m) if m != MapSense::Machine => m,
        _ if s.floating_switch => MapSense::Floating,
        _ if s.ohmic => MapSense::Ohmic,
        _ => MapSense::Floating,
    };
    match sense {
        MapSense::External => s.ext_input,
        MapSense::Ohmic if cfg.thc.interface_enabled => crate::homing::IN_OHMIC,
        _ => s.probe_input,
    }
}

/// Rise of the plate at XY over the plate Z the job's heights are measured
/// from (0 without a height map).
fn map_dz(m: &Option<(mp_core::heightmap::HeightMap, f64)>, x: f64, y: f64) -> f64 {
    m.as_ref().map_or(0.0, |(m, r)| m.at(x, y) - r)
}

/// Ops the host carries out between chunks, with the machine standing still:
/// material probes, the I/O expander and waits. Waits are timed here, not by
/// the controller: an immediate command (Plasma Interface torch on) would
/// otherwise go out while the controller is still in its dwell, and the
/// firmware's dwell command is not bench-verified.
fn is_host_op(o: &Op) -> bool {
    matches!(
        o,
        Op::ProbeMaterial
            | Op::ExpOutput { .. }
            | Op::ExpWait { .. }
            | Op::Dwell { .. }
            | Op::SkipUnless { .. }
            | Op::Skip(_)
            | Op::Halt { .. }
            | Op::Warn(_)
            | Op::SetVar { .. }
    )
}

/// Compile the job's next chunk: from `next_op` up to the next host op
/// (probe, expander) or the end, with heights moved by the last probe's result.
fn compile_chunk<T: Transport>(d: &mut StockDriver<T>, job: &mut HwJob, from: [f64; 3]) {
    let start = job.next_op.min(job.ops.len());
    let end = job.ops[start..].iter().position(is_host_op).map(|k| start + k).unwrap_or(job.ops.len());
    let shift = job.z_shift;
    // Lowest Z (Z soft limit min): nothing goes below it.
    let floor = d.cfg.z.soft_min;
    // Top of travel (once Z is homed): never past it.
    let ceil = if d.z_homed { d.cfg.z.soft_max.max(floor) } else { f64::INFINITY };
    let chunk: Vec<Op> = job.ops[start..end]
        .iter()
        .map(|o| match *o {
            Op::Z { height, feed } => Op::Z { height: (height + shift).clamp(floor, ceil), feed },
            Op::ZAtLeast { height, feed } => Op::ZAtLeast { height: (height + shift).clamp(floor, ceil), feed },
            ref o => o.clone(),
        })
        .collect();
    d.zmap = job.zmap.clone();
    d.fine_cuts = d.cfg.run_z_step > 0.0;
    d.zmap_skip = if job.zmap.is_none() { vec![] } else { mark_ops(&job.ops, &d.cfg) };
    job.cmds = d.compile(from, &chunk, start);
    job.thc_z = None;
    job.thc_since = None;
    job.thc_live = false;
    job.sent = 0;
    job.executing = 0;
    job.next_op = end;
}

/// Z step target for one queued piece of a height-controlled cut: its
/// programmed Z plus the THC correction `offset` [mm] (`None` = a run-on
/// piece: keep the last Z), inside the soft limits `z_lim`, and changing by
/// at most half the piece's XY steps from the last piece's Z (`last_z`), so
/// X/Y stay the axes that set the speed.
fn thc_piece_z(kin: &mp_device::plan::Kin, steps: [i32; 4], prev: Option<[i32; 4]>, last_z: Option<i32>, offset: Option<f64>, z_lim: (f64, f64)) -> i32 {
    let mm = kin.mm(steps);
    let z = match offset {
        Some(off) => kin.steps([mm[0], mm[1], (mm[2] + off).clamp(z_lim.0, z_lim.1)])[2],
        None => last_z.unwrap_or(steps[2]),
    };
    let Some(pz) = last_z else { return z };
    let xy = prev.map_or(0, |p| (steps[0] - p[0]).abs().max((steps[1] - p[1]).abs()));
    let lim = (xy / 2).max(1);
    z.clamp(pz - lim, pz + lim)
}

/// After a pause, find the command to restart: the first one at or after the
/// estimate whose segment the machine has not finished (moves are absolute,
/// so restarting a finished one would drive backwards).
fn pick_resume_cmd(cmds: &[(Command, usize)], est: usize, kin: &mp_device::plan::Kin, pos: [f64; 3]) -> usize {
    let target = |i: usize| -> Option<[f64; 3]> {
        match cmds.get(i)?.0 {
            Command::MoveTo { steps, .. } => Some(kin.mm(steps)),
            Command::XyMove { x, y, .. } => {
                let m = kin.mm([x, y, 0, 0]);
                Some([m[0], m[1], pos[2]])
            }
            _ => None,
        }
    };
    let start = est.saturating_sub(1);
    let mut prev = (0..start).rev().find_map(target).unwrap_or(pos);
    for i in start..cmds.len().min(est + 4) {
        let Some(t) = target(i) else { continue };
        let ab = [t[0] - prev[0], t[1] - prev[1], t[2] - prev[2]];
        let ap = [pos[0] - prev[0], pos[1] - prev[1], pos[2] - prev[2]];
        let l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
        let along = if l2 < 1e-12 { 1.0 } else { (ab[0] * ap[0] + ab[1] * ap[1] + ab[2] * ap[2]) / l2 };
        if along < 0.999 {
            return i;
        }
        prev = t;
    }
    est.min(cmds.len().saturating_sub(1))
}

/// Ops to continue a job at op `t`, plus a map from each new op to the
/// original op index. If op `t` cuts with the torch on, the path's pierce
/// sequence (pierce height, torch on, delay, cut height) is repeated first.
/// Op `t` is a cut with the torch on (a pause there stopped mid-cut).
fn cutting_at(ops: &[Op], t: usize) -> bool {
    matches!(ops.get(t), Some(Op::Cut { .. }))
        && ops[..t].iter().rev().find_map(|o| match o {
            Op::TorchOn { .. } => Some(true),
            Op::TorchOff => Some(false),
            _ => None,
        }) == Some(true)
}

/// Start of the path op `t` belongs to.
fn path_start_of(ops: &[Op], t: usize) -> usize {
    ops[..=t.min(ops.len().saturating_sub(1))].iter().rposition(|o| matches!(o, Op::PathStart { .. })).unwrap_or(t)
}

fn resume_ops(ops: &[Op], t: usize) -> (Vec<Op>, Vec<usize>) {
    let mut out = vec![];
    let mut map = vec![];
    let cutting = matches!(ops.get(t), Some(Op::Cut { .. }))
        && ops[..t].iter().rev().find_map(|o| match o {
            Op::TorchOn { .. } => Some(true),
            Op::TorchOff => Some(false),
            _ => None,
        }) == Some(true);
    if cutting {
        if let Some(on) = ops[..t].iter().rposition(|o| matches!(o, Op::TorchOn { .. })) {
            // The height control's correction is gone: up to travel height,
            // find the plate again (when the job probes), then pierce.
            if ops.iter().any(|o| matches!(o, Op::ProbeMaterial)) {
                if let Some(z) = ops[..on].iter().rposition(|o| matches!(o, Op::ZAtLeast { .. })) {
                    out.push(ops[z].clone());
                    map.push(t);
                }
                out.push(Op::ProbeMaterial);
                map.push(t);
            }
            if let Some(z) = ops[..on].iter().rposition(|o| matches!(o, Op::Z { .. })) {
                out.push(ops[z].clone());
                map.push(t);
            }
            for o in &ops[on..t] {
                if matches!(o, Op::Cut { .. }) {
                    break;
                }
                out.push(o.clone());
                map.push(t);
            }
        }
    }
    // Outputs that were on at the stop (marker mid-mark, "during work") go back on.
    for n in 1..=2u8 {
        let on = ops[..t.min(ops.len())].iter().rev().find_map(|o| match *o {
            Op::Output { n: m, on } if m == n => Some(on),
            _ => None,
        });
        if on == Some(true) {
            out.push(Op::Output { n, on: true });
            map.push(t);
        }
    }
    // So do expander outputs a macro step switched on.
    for n in 1..=EXP_MAX as u8 {
        let on = ops[..t.min(ops.len())].iter().rev().find_map(|o| match *o {
            Op::ExpOutput { n: m, on } if m == n => Some(on),
            _ => None,
        });
        if on == Some(true) {
            out.push(Op::ExpOutput { n, on: true });
            map.push(t);
        }
    }
    for (i, o) in ops.iter().enumerate().skip(t) {
        out.push(o.clone());
        map.push(i);
    }
    (out, map)
}
/// What to do after the arc went out mid-cut (ARC auto restart).
#[derive(Debug, PartialEq)]
enum Restart {
    /// Carry on with these ops (and their map to the original ops).
    Refire(Vec<Op>, Vec<usize>),
    /// Little of the contour was left: go on from this op (its torch off).
    Skip(usize),
    /// Not cutting there: pause as usual.
    No,
}

/// Plan an arc restart: the arc went out during op `t` (a cut) with the head
/// at `pos`. Back up `restart_backup_mm` along the cut with the torch off,
/// wait, re-fire there – in the kerf already cut, so no new pierce hole –
/// cut forward to where it stopped, and carry on from op `t`.
fn plan_restart(ops: &[Op], t: usize, pos: [f64; 3], cfg: &mp_core::config::ThcConfig) -> Restart {
    use mp_core::Point;
    let Some(&Op::Cut { to, feed, thc }) = ops.get(t) else { return Restart::No };
    let Some(on) = ops[..t].iter().rposition(|o| matches!(o, Op::TorchOn { .. })) else { return Restart::No };
    if ops[on..t].iter().any(|o| matches!(o, Op::TorchOff)) {
        return Restart::No;
    }
    let here = Point::new(pos[0], pos[1]);
    // Little left of this contour (lead-out, last corner): move on.
    let off = ops[t..].iter().position(|o| matches!(o, Op::TorchOff)).map(|k| t + k);
    let mut left = here.dist(to);
    let mut last = to;
    for o in &ops[t + 1..off.unwrap_or(ops.len())] {
        if let Op::Cut { to: q, .. } = *o {
            left += last.dist(q);
            last = q;
        }
    }
    if let Some(off) = off {
        if left < cfg.restart_skip_end_mm {
            return Restart::Skip(off);
        }
    }
    // The cut so far: where the torch fired, then each cut point, then here.
    let mut xy = Point::default();
    for o in &ops[..on] {
        match *o {
            Op::Rapid(p) | Op::RapidAbs(p) | Op::Cut { to: p, .. } => xy = p,
            Op::Park { x, y, .. } => xy = Point::new(x.unwrap_or(xy.x), y.unwrap_or(xy.y)),
            _ => {}
        }
    }
    let mut done = vec![xy];
    done.extend(ops[on..t].iter().filter_map(|o| if let Op::Cut { to, .. } = *o { Some(to) } else { None }));
    // Points going back from here, `restart_backup_mm` at most.
    let mut back = vec![];
    let (mut from, mut need) = (here, cfg.restart_backup_mm.max(0.0));
    for &p in done.iter().rev() {
        if need <= 1e-9 {
            break;
        }
        let d = from.dist(p);
        if d < 1e-9 {
            continue;
        }
        if d >= need {
            let k = need / d;
            back.push(Point::new(from.x + (p.x - from.x) * k, from.y + (p.y - from.y) * k));
            need = 0.0;
        } else {
            back.push(p);
            need -= d;
            from = p;
        }
    }
    // Heights of the original fire: the Z it fired at, the Z it cut at.
    let fire_z = ops[..on].iter().rev().find(|o| matches!(o, Op::Z { .. })).cloned();
    let cut_z = ops[on..t].iter().rev().find(|o| matches!(o, Op::Z { .. })).cloned();
    let wait_arc_ok = matches!(ops[on], Op::TorchOn { wait_arc_ok: true });

    let mut out = vec![];
    for &p in &back {
        out.push(Op::Cut { to: p, feed, thc: false });
    }
    out.extend(fire_z);
    if cfg.restart_delay_ms > 0 {
        out.push(Op::Dwell { ms: cfg.restart_delay_ms });
    }
    out.push(Op::TorchOn { wait_arc_ok });
    if cfg.restart_pierce_ms > 0 {
        out.push(Op::Dwell { ms: cfg.restart_pierce_ms });
    }
    out.extend(cut_z);
    for &p in back.iter().rev().skip(1) {
        out.push(Op::Cut { to: p, feed, thc });
    }
    if !back.is_empty() {
        out.push(Op::Cut { to: here, feed, thc });
    }
    let mut map = vec![t; out.len()];
    for (i, o) in ops.iter().enumerate().skip(t) {
        out.push(o.clone());
        map.push(i);
    }
    Restart::Refire(out, map)
}

/// Jog creep: distance and speed at the start of a held jog.
const JOG_CREEP_MM: f64 = 1.0;
const JOG_CREEP_FEED: f64 = 240.0;
/// A jog let go before this far stops at once (no gentle stop) [mm].
const JOG_SHORT_MM: f64 = 10.0;

/// Arc voltage under which the arc counts as out [V] (it reads ~0 V then;
/// a cutting arc is 80–180 V).
const ARC_GONE_V: i32 = 15;

/// The Plasma Interface's arc voltage reading says there is an arc (999 =
/// over range, still an arc).
pub(crate) fn arc_present(volts: i32) -> bool {
    volts >= ARC_GONE_V
}

/// `Cmd::Output` number for the torch itself, however it is fired (Plasma
/// Interface or OUT1). 1 and 2 are the controller's OUT1 / OUT2 pins.
pub const TORCH: u8 = 0;

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// A held jog on the controller: the pieces queued so far end at `next`,
/// moving at `v` [mm/s] there; `dist` = travelled since it started (creep).
#[derive(Debug, Clone, Copy)]
struct HwJog {
    next: [f64; 3],
    v: [f64; 3],
    dist: f64,
}

/// Length of one streamed jog piece [s].
const JOG_DT: f64 = 0.05;

fn norm3(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// Velocity [mm/s] a jog aims for: unit `dir` at `feed` [mm/min] (a stick
/// pushed part-way sends a lower feed).
fn jog_want(dir: [f64; 3], feed: f64) -> [f64; 3] {
    let v = feed / 60.0;
    [dir[0] * v, dir[1] * v, dir[2] * v]
}

/// Where a jog may go: the soft limits on homed axes (Z always), else open.
fn jog_bounds(cfg: &MachineConfig, homed: [bool; 3], measuring: bool) -> ([f64; 3], [f64; 3]) {
    let axes = [&cfg.x, &cfg.y, &cfg.z];
    let mut lo = [-1e9; 3];
    let mut hi = [1e9; 3];
    for i in 0..3 {
        if i == 2 || (cfg.soft_limits && !measuring && homed[i]) {
            lo[i] = axes[i].soft_min.min(axes[i].soft_max);
            hi[i] = axes[i].soft_max;
        }
    }
    (lo, hi)
}

/// One step (`dt` s) of a smooth jog from `pos` moving at `v` [mm/s]:
/// the velocity goes straight toward `want` at the axes' acceleration
/// (so a change of direction curves round instead of stopping), and never
/// faster than it can stop before the travel limits. From rest (or nearly)
/// it may start at once at the creep speed, like the firmware's start
/// speed; `creep` (still in the first JOG_CREEP_MM) holds it there.
/// Returns the new velocity and where the step ends.
fn jog_advance(cfg: &MachineConfig, v: [f64; 3], want: [f64; 3], pos: [f64; 3], lo: [f64; 3], hi: [f64; 3], dt: f64, creep: bool) -> ([f64; 3], [f64; 3]) {
    let acc = [cfg.x.accel, cfg.y.accel, cfg.z.accel];
    let vc = JOG_CREEP_FEED / 60.0;
    let mut w = want;
    let wl = norm3(w);
    if creep && wl > vc {
        w = [w[0] * vc / wl, w[1] * vc / wl, w[2] * vc / wl];
    }
    let dv = [w[0] - v[0], w[1] - v[1], w[2] - v[2]];
    let dl = norm3(dv);
    let mut k = 1.0;
    if dl > 1e-9 {
        let mut kk = f64::INFINITY;
        for i in 0..3 {
            if dv[i].abs() > 1e-12 && acc[i] > 0.0 {
                kk = kk.min(acc[i] * dt / dv[i].abs());
            }
        }
        if norm3(v) <= vc + 1e-9 {
            kk += vc / dl;
        }
        k = kk.min(1.0);
    }
    let mut nv = [v[0] + dv[0] * k, v[1] + dv[1] * k, v[2] + dv[2] * k];
    let mut to = pos;
    for i in 0..3 {
        // Already outside a limit: free to come back, not to go further.
        let (l, h) = (lo[i].min(pos[i]), hi[i].max(pos[i]));
        let a = if acc[i] > 0.0 { acc[i] } else { 1e6 };
        if nv[i] > 0.0 {
            nv[i] = nv[i].min((2.0 * a * (h - pos[i])).sqrt());
        } else if nv[i] < 0.0 {
            nv[i] = nv[i].max(-(2.0 * a * (pos[i] - l)).sqrt());
        }
        to[i] = (pos[i] + (v[i] + nv[i]) / 2.0 * dt).clamp(l, h);
    }
    (nv, to)
}

/// Stream pieces of a held jog until `ahead` are queued (`queued` now).
fn jog_fill<T: Transport>(d: &mut StockDriver<T>, cfg: &MachineConfig, j: &mut HwJog, want: [f64; 3], lo: [f64; 3], hi: [f64; 3], ahead: u16, mut queued: u16) -> Result<(), String> {
    for _ in 0..8 {
        if queued >= ahead {
            break;
        }
        let (nv, to) = jog_advance(cfg, j.v, want, j.next, lo, hi, JOG_DT, j.dist < JOG_CREEP_MM);
        j.v = nv;
        let len = dist3(j.next, to);
        // Held against a limit (or nothing to do yet): send nothing.
        if len < 0.002 {
            break;
        }
        let feed = (len / JOG_DT * 60.0).max(1.0);
        queued = d.jog_segment(j.next, to, feed).map_err(|e| e.to_string())?.queued;
        j.dist += len;
        j.next = to;
    }
    Ok(())
}

/// Pieces that bring a released jog to rest: from `next` (the end of what
/// is queued, moving at `v` [mm/s]) straight on, slowing at the axes'
/// acceleration in short steps, never past the travel limits. `feed`:
/// the jog's speed, for how far it may run on (Settings: jog stop).
fn gentle_stop(cfg: &MachineConfig, v: [f64; 3], next: [f64; 3], feed: f64, lo: [f64; 3], hi: [f64; 3]) -> Vec<([f64; 3], f64)> {
    let s = norm3(v);
    if s < 1e-6 {
        return vec![];
    }
    let u = [v[0] / s, v[1] / s, v[2] / s];
    let accs = [cfg.x.accel, cfg.y.accel, cfg.z.accel];
    let a = (0..3).filter(|&i| u[i].abs() > 1e-9 && accs[i] > 0.0).map(|i| accs[i] / u[i].abs()).fold(f64::INFINITY, f64::min);
    if !a.is_finite() {
        return vec![];
    }
    // Room before a limit along the way.
    let room = (0..3)
        .filter(|&i| u[i].abs() > 1e-9)
        .map(|i| if u[i] > 0.0 { (hi[i].max(next[i]) - next[i]) / u[i] } else { (next[i] - lo[i].min(next[i])) / -u[i] })
        .fold(f64::INFINITY, f64::min);
    // At most jog_stop_mm from full speed; under half the jog speed it
    // just stops (a short stair, ~0.5 mm). In between it grows with speed.
    let vf = feed / 60.0;
    let frac = (s / vf.max(1e-9)).clamp(0.0, 1.0);
    let cap = if frac < 0.5 { 0.5 } else { 0.5 + (cfg.jog_stop_mm.max(0.5) - 0.5) * (frac - 0.5) / 0.5 };
    let total = (s * s / (2.0 * a)).min(cap).min(room);
    if total < 0.2 {
        return vec![];
    }
    let a = a.max(s * s / (2.0 * total.max(1e-6)));
    // Even steps in speed (shorter ones near the end), so the last is
    // almost at rest when the queue runs out.
    let n = (total / 0.5).ceil().clamp(4.0, 40.0) as usize;
    let mut out = vec![];
    for i in 1..=n {
        let vi = s * (1.0 - i as f64 / n as f64);
        let d = ((s * s - vi * vi) / (2.0 * a)).min(total);
        let f = (60.0 * s * (1.0 - (i as f64 - 0.5) / n as f64)).max(20.0);
        out.push(([next[0] + u[0] * d, next[1] + u[1] * d, next[2] + u[2] * d], f));
    }
    out
}
/// The controller thread's heartbeat: a second thread writes to PlasmLogic's log
/// file when it has been stuck on one thing for over 3 s (a freeze), and
/// again when it carries on, so a freeze can be traced afterwards.
mod watchdog {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static T0: OnceLock<Instant> = OnceLock::new();
    static BEAT: AtomicU64 = AtomicU64::new(0);
    static DOING: Mutex<String> = Mutex::new(String::new());

    fn now_ms() -> u64 {
        T0.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    /// What it is starting on now.
    pub fn beat(what: &str) {
        BEAT.store(now_ms(), Ordering::Relaxed);
        if let Ok(mut d) = DOING.lock() {
            d.clear();
            d.push_str(&short(what));
        }
    }

    pub fn short(s: &str) -> String {
        s.chars().take(160).collect()
    }

    pub fn start() {
        beat("start");
        let _ = std::thread::Builder::new().name("watchdog".into()).spawn(|| {
            let mut stuck_since: Option<u64> = None;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let age = now_ms().saturating_sub(BEAT.load(Ordering::Relaxed));
                let doing = DOING.lock().map(|d| d.clone()).unwrap_or_default();
                match (age > 3000, stuck_since) {
                    (true, None) => {
                        stuck_since = Some(now_ms() - age);
                        crate::crash::log_to_file(&format!("[freeze] controller thread stuck for {:.1} s in: {doing}", age as f64 / 1000.0));
                    }
                    (false, Some(t)) => {
                        crate::crash::log_to_file(&format!("[freeze] carried on after {:.1} s", (now_ms() - t) as f64 / 1000.0));
                        stuck_since = None;
                    }
                    _ => {}
                }
            }
        });
    }
}
fn log_line(log: &mut VecDeque<String>, msg: String) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(Instant::now).elapsed();
    if std::env::var_os("PLASMLOGIC_TRACE").is_some() {
        eprintln!("log: {msg}");
    }
    let line = format!("[{}]  {msg}", fmt_dur(t));
    crate::crash::log_to_file(&line);
    log.push_back(line);
    while log.len() > 300 {
        log.pop_front();
    }
}

pub fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thc::ThcState;

    #[test]
    fn saved_position_comes_back() {
        let p = SavedPos { origin: [100, -50, 2000, 0], steps: [900, 450, 1500, 0], homed: [true, true, true], z_from_switch: true };
        // Controller stayed on, nothing moved: all of it, homing too.
        assert_eq!(p.restore(p.steps, true), (p.origin, [true; 3], "Position kept"));
        // Stayed on but moved by another program: same zero, not homed.
        let (o, h, _) = p.restore([1000, 450, 1500, 0], true);
        assert_eq!((o, h), (p.origin, [false; 3]));
        // Power cut: counters back at 0, the machine is where it was.
        let (o, h, _) = p.restore([0; 4], false);
        assert_eq!(h, [false; 3]);
        let mm_before: Vec<i32> = (0..4).map(|i| p.steps[i] - p.origin[i]).collect();
        let mm_after: Vec<i32> = (0..4).map(|i| 0 - o[i]).collect();
        assert_eq!(mm_before, mm_after);
        // The file round-trips.
        let f = std::env::temp_dir().join(format!("ng_pos_{}.toml", std::process::id()));
        p.save(&f);
        assert_eq!(SavedPos::load(&f), Some(p));
        let _ = std::fs::remove_file(f);
    }
    use mp_core::Point;

    fn worker(cfg: MachineConfig) -> Worker {
        let (_tx, rx) = mpsc::channel();
        let mut w = Worker::new(cfg, Arc::new(Mutex::new(MachineState::default())), rx, Box::new(|| {}));
        w.user_offline = true;
        w
    }

    /// Stress: 100 mm step jogs in every direction, pressed at random
    /// moments, near and past soft limits; never hangs, always comes to rest.
    #[test]
    fn step_jog_stress() {
        let mut cfg = MachineConfig::default();
        cfg.soft_limits = true;
        cfg.x.soft_min = 0.0;
        cfg.x.soft_max = 300.0;
        cfg.y.soft_min = 0.0;
        cfg.y.soft_max = 300.0;
        let mut w = worker(cfg);
        w.st.homed_axes = [true; 3];
        w.st.pos = [150.0, 150.0, -10.0];
        let t0 = Instant::now();
        let mut seed = 12345u32;
        for k in 0..20_000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            if seed % 7 == 0 {
                let d = (seed / 7 % 8) as usize;
                let dirs = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [1, 1, 0], [-1, 1, 0], [0, 0, 1], [0, 0, -1]];
                let p = w.st.pos;
                let dd = dirs[d];
                let target = [(dd[0] != 0).then(|| p[0] + dd[0] as f64 * 100.0), (dd[1] != 0).then(|| p[1] + dd[1] as f64 * 100.0), (dd[2] != 0).then(|| p[2] + dd[2] as f64 * 100.0)];
                w.handle(Cmd::StepJog { target, feed: 3000.0 });
            }
            w.tick_sim(0.01);
            assert!(w.st.pos.iter().all(|v| v.is_finite()), "tick {k}: {:?}", w.st.pos);
        }
        assert!(t0.elapsed().as_secs() < 10);
    }

    /// A power cut drops every input at once: E-STOP latches, but no
    /// collision warning on top of it.
    #[test]
    fn power_cut_is_estop_not_collision() {
        let mut cfg = MachineConfig::default();
        cfg.io.use_collision = true;
        cfg.io.use_estop = true;
        let mut w = worker(cfg);
        w.st.pos = [100.0, 100.0, -10.0];
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 3000.0 });
        let loaded = 0x10_0000u32;
        w.check_inputs(Diag { flags: loaded, ..Default::default() });
        let seq = w.st.notice_seq;
        w.check_inputs(Diag { flags: loaded | 1 << IN_ESTOP | 1 << IN_COLLISION, ..Default::default() });
        assert!(w.st.estop, "E-STOP latched");
        assert_eq!(w.st.notice_seq, seq, "no collision warning: {:?}", w.st.notice);
        // Power back, E-STOP not pressed: Unlock works.
        w.check_inputs(Diag { flags: loaded, ..Default::default() });
        w.handle(Cmd::Unlock);
        assert!(!w.st.estop);
    }

    /// Step jog presses while it is still moving are ignored.
    #[test]
    fn step_jog_ignored_while_moving() {
        let mut w = worker(MachineConfig::default());
        w.st.pos = [100.0, 100.0, -10.0];
        w.handle(Cmd::StepJog { target: [Some(200.0), None, None], feed: 3000.0 });
        assert_eq!(w.target.map(|t| t.0[0]), Some(200.0));
        w.handle(Cmd::StepJog { target: [None, Some(0.0), None], feed: 3000.0 });
        assert_eq!(w.target.map(|t| t.0), Some([200.0, 100.0, -10.0]), "second press ignored");
        for _ in 0..1000 {
            w.tick_sim(0.01);
        }
        assert_eq!(w.st.run, RunState::Idle);
        w.handle(Cmd::StepJog { target: [None, Some(0.0), None], feed: 3000.0 });
        assert!(w.target.is_some(), "at rest: runs");
    }

    /// Several step jogs pressed while moving: at rest they run one at a
    /// time instead of looping for ever (the program froze).
    #[test]
    fn queued_step_jogs_do_not_loop() {
        let mut w = worker(MachineConfig::default());
        w.hw_braking = true;
        for x in [10.0, 20.0, 30.0] {
            w.handle(Cmd::MoveTo { target: [Some(x), None, None], feed: 3000.0 });
        }
        assert_eq!(w.deferred.len(), 3, "held while moving");
        // Still moving when they're replayed: each goes back once, in order.
        w.run_deferred();
        assert_eq!(w.deferred.len(), 3);
        assert!(matches!(w.deferred[0], Cmd::MoveTo { target: [Some(x), None, None], .. } if x == 10.0));
        // At rest: the first runs.
        w.hw_braking = false;
        w.run_deferred();
        assert_eq!(w.target.map(|t| t.0[0]), Some(30.0), "simulator: each go-to replaces the last");
    }

    /// Material detect: a Z-down jog or go-to stops when it closes, and Z
    /// can't be driven lower while it is closed (up and X/Y still can).
    #[test]
    fn material_detect_blocks_z_down() {
        let mut w = worker(MachineConfig::default());
        let tick = |w: &mut Worker, n: usize| {
            for _ in 0..n {
                w.tick_sim(0.01);
            }
        };
        w.handle(Cmd::JogStart { dir: [0.0, 0.0, -1.0], feed: 600.0 });
        tick(&mut w, 20);
        let z = w.st.pos[2];
        assert!(z < w.cfg.z.soft_max, "jogging down");
        w.handle(Cmd::SimInput { n: crate::homing::IN_MATERIAL, on: true });
        assert!(w.jog.is_none(), "jog stopped by material detect");
        tick(&mut w, 20);
        assert_eq!(w.st.pos[2], z, "Z stays where it touched");
        // Closed: no lower, by jog or go-to.
        w.handle(Cmd::JogStart { dir: [0.0, 0.0, -1.0], feed: 600.0 });
        assert!(w.jog.is_none(), "Z- jog refused");
        w.handle(Cmd::MoveTo { target: [None, None, Some(z - 5.0)], feed: 600.0 });
        assert!(w.target.is_none(), "lower go-to refused");
        // Up and sideways are fine.
        w.handle(Cmd::JogStart { dir: [0.0, 0.0, 1.0], feed: 600.0 });
        assert!(w.jog.is_some(), "Z+ jog allowed");
        w.handle(Cmd::JogStop);
        w.handle(Cmd::MoveTo { target: [Some(10.0), None, None], feed: 600.0 });
        assert!(w.target.is_some(), "X/Y go-to allowed");
        tick(&mut w, 500);
        // A go-to down stops when the switch closes on the way.
        w.handle(Cmd::SimInput { n: crate::homing::IN_MATERIAL, on: false });
        let low = w.cfg.z.soft_min + 1.0;
        w.handle(Cmd::MoveTo { target: [None, None, Some(low)], feed: 600.0 });
        tick(&mut w, 30);
        w.handle(Cmd::SimInput { n: crate::homing::IN_MATERIAL, on: true });
        assert!(w.target.is_none(), "go-to stopped by material detect");
        assert!(w.st.pos[2] > low);
    }

    /// The torch switched on by hand: when the arc goes out it is switched
    /// off, so the button and the flame on screen go out too.
    #[test]
    fn manual_torch_goes_off_when_the_arc_is_lost() {
        let mut w = worker(MachineConfig::default());
        w.handle(Cmd::Output { n: TORCH, on: true });
        assert!(w.st.torch);
        w.handle(Cmd::SimArcLoss);
        assert!(!w.st.torch, "torch off after the arc went out");
    }

    #[test]
    fn zero_volts_means_the_arc_is_out() {
        assert!(!arc_present(0), "0 V = arc out");
        assert!(!arc_present(5), "noise near 0 V = arc out");
        assert!(arc_present(120), "cutting voltage = arc");
        assert!(arc_present(999), "over range = arc");
    }

    /// A simulated cut over the uneven plate: THC keeps the torch ~2.5 mm
    /// above it (95 V) and holds Z through the corner (anti-dive).
    #[test]
    fn sim_thc_follows_uneven_plate_and_holds_in_corners() {
        let mut cfg = MachineConfig::default();
        cfg.thc.interface_enabled = true;
        let mut w = worker(cfg);
        w.handle(Cmd::SimPlate(true));
        w.handle(Cmd::ThcTarget(95.0));
        let cut = |x, y| Op::Cut { to: Point::new(x, y), feed: 2540.0, thc: true };
        let ops = vec![
            Op::Rapid(Point::new(50.0, 100.0)),
            Op::Z { height: 2.5, feed: 1000.0 },
            Op::TorchOn { wait_arc_ok: false },
            cut(450.0, 100.0),
            cut(450.0, 300.0),
            Op::TorchOff,
        ];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "t".into() });
        let (mut worst, mut zmin, mut zmax, mut anti_dive) = (0.0f64, f64::MAX, f64::MIN, false);
        for _ in 0..200_000 {
            if !w.tick_sim(0.004) && w.program.is_none() {
                break;
            }
            let Some(v) = w.st.thc else { continue };
            anti_dive |= v.state == ThcState::AntiDive;
            if matches!(v.state, ThcState::OnTarget | ThcState::Raising | ThcState::Lowering) {
                worst = worst.max((v.height - 2.5).abs());
                zmin = zmin.min(w.st.pos[2]);
                zmax = zmax.max(w.st.pos[2]);
            }
        }
        assert!(w.program.is_none(), "job finished");
        assert!(worst < 0.7, "height error {worst:.2} mm");
        assert!(zmax - zmin > 2.0, "the torch rode the hills ({:.2} mm)", zmax - zmin);
        assert!(anti_dive, "the corner slowed the machine enough to hold THC");
    }

    /// Simulated expander: tower lights follow the job, a "Required" input
    /// (air pressure) blocks the start and pauses a running job, and macro
    /// steps switch outputs and wait for inputs.
    #[test]
    fn sim_expander_lights_interlock_and_macro_steps() {
        let mut cfg = MachineConfig::default();
        cfg.expander.enabled = true;
        cfg.expander.port = crate::expander::SIM_PORT.into();
        let mut w = worker(cfg);
        let tick = |w: &mut Worker| {
            w.tick_sim(0.01);
            w.tick_exp();
        };
        tick(&mut w);
        // Default outputs: 1 green = running, 2 amber = paused, 3 red = not running.
        assert_eq!(w.st.exp.outputs & 0b111, 0b100, "red while stopped");

        let job = vec![
            Op::TorchOn { wait_arc_ok: false },
            Op::ExpOutput { n: 5, on: true },
            Op::ExpWait { n: 2, on: true, timeout_ms: 60_000 },
            Op::Cut { to: Point::new(300.0, 0.0), feed: 600.0, thc: false },
            Op::TorchOff,
        ];
        w.handle(Cmd::Run { ops: job.clone(), start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Idle, "air pressure (input 1, Required) is off: not started");

        w.handle(Cmd::SimExpInput { n: 1, on: true });
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Running);
        tick(&mut w);
        assert_eq!(w.st.exp.outputs & 0b1_0111, 0b1_0001, "green on, relay 5 switched by the step");
        assert_eq!(w.st.pos[0], 0.0, "waiting for input 2 before the cut");
        w.handle(Cmd::SimExpInput { n: 2, on: true });
        tick(&mut w);
        tick(&mut w);
        assert!(w.st.pos[0] > 0.0, "input 2 closed: cutting");

        // Air pressure drops mid-cut: paused, amber.
        w.handle(Cmd::SimExpInput { n: 1, on: false });
        assert_eq!(w.st.run, RunState::Paused);
        tick(&mut w);
        assert_eq!(w.st.exp.outputs & 0b111, 0b010, "amber while paused");
        w.handle(Cmd::Resume);
        assert_eq!(w.st.run, RunState::Paused, "no resume without air");
        w.handle(Cmd::SimExpInput { n: 1, on: true });
        w.handle(Cmd::Resume);
        assert_eq!(w.st.run, RunState::Running);

        // STOP: relay 5 ("off on STOP") goes off, red again.
        w.handle(Cmd::Stop);
        tick(&mut w);
        assert_eq!(w.st.exp.outputs & 0b1_0111, 0b0_0100);
    }

    /// Debug: any expander output can be forced on / off and back to its
    /// mode; a forced input reads closed; a job lets go of them all.
    #[test]
    fn debug_forces_expander_outputs_and_inputs() {
        let mut cfg = MachineConfig::default();
        cfg.expander.enabled = true;
        cfg.expander.port = crate::expander::SIM_PORT.into();
        let mut w = worker(cfg);
        w.tick_exp();
        let idle = w.st.exp.outputs;
        w.handle(Cmd::ForceExpOutput { n: 1, to: Some(true) });
        w.handle(Cmd::ForceExpOutput { n: 2, to: Some(false) });
        assert_eq!(w.st.exp.outputs & 0b11, 0b01, "1 forced on, 2 forced off");
        w.handle(Cmd::ForceExpOutput { n: 1, to: None });
        w.handle(Cmd::ForceExpOutput { n: 2, to: None });
        assert_eq!(w.st.exp.outputs, idle, "back to their modes");
        w.handle(Cmd::ForceExpInput { n: 3, on: true });
        assert!(w.st.exp.input(3));
        w.handle(Cmd::Run { ops: vec![Op::Cut { to: Point::new(10.0, 0.0), feed: 600.0, thc: false }], start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert!(w.st.exp.input(3), "forcing stays on through a job (debug while running)");
        w.handle(Cmd::ReleaseForced);
        assert_eq!(w.st.exp_forced, [0; 3], "Release all lets go");
    }

    /// "For at least": a rule acts only once its condition has held that
    /// long; a blip shorter than that does nothing.
    #[test]
    fn rule_waits_for_its_hold_time() {
        use mp_core::config::{LogicVar, Rule, RuleAction};
        let mut cfg = MachineConfig::default();
        cfg.vars = vec![LogicVar { name: "in".into(), start_on: false }, LogicVar { name: "out".into(), start_on: false }];
        cfg.rules = vec![Rule {
            name: "held".into(),
            enabled: true,
            when: Cond::Group { any: false, not: false, items: vec![Cond::Var { n: 0, on: true }] },
            actions: vec![RuleAction::SetVar { n: 1, on: true }],
            children: vec![],
            hold_ms: 150,
        }];
        let mut w = worker(cfg);
        w.tick_rules();
        // A short blip: nothing.
        w.handle(Cmd::SetVar { n: 0, on: true });
        w.tick_rules();
        std::thread::sleep(Duration::from_millis(40));
        w.handle(Cmd::SetVar { n: 0, on: false });
        w.tick_rules();
        assert!(!w.st.vars[1], "a blip does not set it off");
        // Held: acts after the time.
        w.handle(Cmd::SetVar { n: 0, on: true });
        w.tick_rules();
        assert!(!w.st.vars[1], "not yet");
        std::thread::sleep(Duration::from_millis(200));
        w.tick_rules();
        assert!(w.st.vars[1], "held long enough");
    }

    /// Steps that use the expander don't start without it.
    #[test]
    fn expander_steps_need_the_expander() {
        let mut w = worker(MachineConfig::default());
        let job = vec![Op::ExpOutput { n: 3, on: true }, Op::Cut { to: Point::new(10.0, 0.0), feed: 600.0, thc: false }];
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Idle);
        assert!(w.st.log.back().is_some_and(|l| l.contains("expander isn't connected")));
    }

    /// Pause while marking: the marker output goes off and comes back on
    /// resume; STOP switches job outputs off.
    #[test]
    fn pause_switches_the_marker_off_and_stop_ends_job_outputs() {
        use mp_core::config::OutputMode;
        let mut cfg = MachineConfig::default();
        cfg.io.out2 = OutputMode::Pen;
        cfg.expander.enabled = true;
        cfg.expander.port = crate::expander::SIM_PORT.into();
        let mut w = worker(cfg);
        w.handle(Cmd::SimExpInput { n: 1, on: true });
        let job = vec![
            Op::Output { n: 2, on: true },
            Op::ExpOutput { n: 6, on: true },
            Op::Cut { to: Point::new(300.0, 0.0), feed: 600.0, thc: false },
            Op::Output { n: 2, on: false },
        ];
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Running);
        for _ in 0..5 {
            w.tick_sim(0.01);
        }
        assert!(w.st.out2 && w.exp_manual & (1 << 5) != 0, "marker and relay 6 on");
        w.handle(Cmd::Pause);
        assert!(!w.st.out2, "marker off while paused");
        assert_eq!(w.exp_manual & (1 << 5), 0, "relay 6 off while paused");
        w.handle(Cmd::Resume);
        assert!(w.st.out2 && w.exp_manual & (1 << 5) != 0, "back on after resume");
        w.handle(Cmd::Stop);
        assert!(!w.st.out2 && !w.st.out1);
        assert_eq!(w.exp_manual & (1 << 5), 0, "relay 6 off after STOP");
    }

    /// Input rules: air pressure OFF blocks the start and pauses a running
    /// job with its warning screen; macro IF / Pause / Show warning steps.
    #[test]
    fn sim_input_rules_and_macro_logic() {
        use mp_core::config::{Rule, WarningScreen};
        let mut cfg = MachineConfig::default();
        cfg.warnings.push(WarningScreen { title: "Air low".into(), ..Default::default() });
        // Input 2 (index 7) is the air pressure switch.
        cfg.rules.push(Rule {
            name: "Air".into(),
            when: Cond::Group { any: false, not: false, items: vec![Cond::Input { src: InSrc::Controller(7), on: false }] },
            actions: vec![RuleAction::BlockStart, RuleAction::Pause, RuleAction::Warn(0)],
            ..Default::default()
        });
        let mut w = worker(cfg);
        let tick = |w: &mut Worker, n: usize| {
            for _ in 0..n {
                w.tick_sim(0.01);
                w.tick_rules();
                // Waits are timed in real time.
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        tick(&mut w, 1);
        assert_eq!(w.st.warn_seq, 0, "a rule already true at start-up stays quiet");
        let job = vec![Op::TorchOn { wait_arc_ok: false }, Op::Cut { to: Point::new(300.0, 0.0), feed: 600.0, thc: false }, Op::TorchOff];
        w.handle(Cmd::Run { ops: job.clone(), start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Idle, "air off: not started");
        assert_eq!((w.st.warn_seq, w.st.warn_idx), (1, 0), "its warning screen");
        // Macros without the torch still run.
        w.handle(Cmd::Run { ops: vec![Op::Dwell { ms: 1 }], start_at: 0, work_z: 0.0, label: "Macro".into() });
        assert_eq!(w.st.run, RunState::Running);
        tick(&mut w, 5);
        assert_eq!(w.st.run, RunState::Idle);

        w.handle(Cmd::SimInput { n: 7, on: true });
        tick(&mut w, 1);
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Running);
        tick(&mut w, 10);
        w.handle(Cmd::SimInput { n: 7, on: false });
        tick(&mut w, 1);
        assert_eq!(w.st.run, RunState::Paused, "air dropped mid-cut: paused");
        assert_eq!(w.st.warn_seq, 2);
        w.handle(Cmd::Resume);
        assert_eq!(w.st.run, RunState::Paused, "no resume while the rule holds");
        w.handle(Cmd::Stop);

        // Macro logic: IF input 1 (index 6) is ON → Warn, else Pause.
        let steps = [
            mp_core::config::MacroStep::If(InSrc::Controller(6), true),
            mp_core::config::MacroStep::Warn(0),
            mp_core::config::MacroStep::Else,
            mp_core::config::MacroStep::Pause,
            mp_core::config::MacroStep::EndIf,
            mp_core::config::MacroStep::Wait(10),
        ];
        let mut ops = vec![];
        mp_core::toolpath::macro_ops(&steps, &w.cfg, 0.0, Point::default(), &mut ops);
        let before = w.st.warn_seq;
        w.handle(Cmd::Run { ops: ops.clone(), start_at: 0, work_z: 0.0, label: "Macro".into() });
        tick(&mut w, 3);
        assert_eq!(w.st.run, RunState::Paused, "input 1 off: the ELSE branch paused");
        assert_eq!(w.st.warn_seq, before, "no warning");
        w.handle(Cmd::Resume);
        tick(&mut w, 10);
        assert_eq!(w.st.run, RunState::Idle, "Resume carried on to the end");
        w.handle(Cmd::SimInput { n: 6, on: true });
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Macro".into() });
        tick(&mut w, 10);
        assert_eq!(w.st.run, RunState::Idle, "input 1 on: no pause");
        assert_eq!(w.st.warn_seq, before + 1, "the IF branch showed the warning");
    }

    /// Layered rules on machine states: "While cutting" → "Input 1 ON →
    /// stop"; "Job starting" → expander output; "Job finished" → warning.
    #[test]
    fn sim_layered_rules_on_machine_states() {
        use mp_core::config::{Rule, WarningScreen};
        let mut cfg = MachineConfig::default();
        cfg.expander.enabled = true;
        cfg.expander.port = "SIM".into();
        cfg.expander.outputs[5].mode = ExpOutMode::Manual;
        cfg.expander.inputs[0].mode = ExpInMode::Show; // no "Required" air input here
        cfg.warnings.push(WarningScreen { title: "Done".into(), ..Default::default() });
        let state = |s| Cond::Group { any: false, not: false, items: vec![Cond::State { state: s, is: true }] };
        cfg.rules = vec![
            Rule {
                name: "While cutting".into(),
                when: state(MachState::Cutting),
                actions: vec![],
                children: vec![Rule {
                    name: "Input 1".into(),
                    when: Cond::Group { any: false, not: false, items: vec![Cond::Input { src: InSrc::Controller(6), on: true }] },
                    actions: vec![RuleAction::Stop],
                    ..Default::default()
                }],
                ..Default::default()
            },
            Rule { name: "Start".into(), when: state(MachState::Starting), actions: vec![RuleAction::ExpOutput { n: 6, on: true }], ..Default::default() },
            Rule { name: "Done".into(), when: state(MachState::Finished), actions: vec![RuleAction::Warn(0)], ..Default::default() },
        ];
        let mut w = worker(cfg);
        let tick = |w: &mut Worker, n: usize| {
            for _ in 0..n {
                w.tick_sim(0.01);
                w.tick_exp();
                w.tick_rules();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        tick(&mut w, 2);
        // Input 1 on while not cutting: nothing.
        w.handle(Cmd::SimInput { n: 6, on: true });
        tick(&mut w, 2);
        let job = vec![Op::TorchOn { wait_arc_ok: false }, Op::Cut { to: Point::new(30.0, 0.0), feed: 600.0, thc: false }, Op::TorchOff];
        w.handle(Cmd::Run { ops: job.clone(), start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Running, "no rule blocks the start");
        assert!(w.exp_manual & (1 << 5) != 0, "\"Job starting\" switched expander output 6 on");
        tick(&mut w, 3);
        assert_eq!(w.st.run, RunState::Idle, "cutting with input 1 on: the inner rule stopped it");
        assert_eq!(w.st.warn_seq, 0, "stopped, not finished");

        w.handle(Cmd::SimInput { n: 6, on: false });
        tick(&mut w, 2);
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        for _ in 0..2000 {
            tick(&mut w, 1);
            if w.st.run == RunState::Idle {
                break;
            }
        }
        tick(&mut w, 2);
        assert_eq!(w.st.warn_seq, 1, "\"Job finished\" showed its warning once");
    }

    /// A rule "Moving AND Input 1 ON → stop + warning" fires while a job is
    /// already running, also when Input 1 itself is set to Stop.
    #[test]
    fn sim_pause_mid_cut_asks_and_resumes_either_way() {
        let job = vec![
            Op::PathStart { index: 0 },
            Op::ZAtLeast { height: 10.0, feed: 3000.0 },
            Op::Rapid(Point::new(0.0, 0.0)),
            Op::ProbeMaterial,
            Op::Z { height: 3.0, feed: 3000.0 },
            Op::TorchOn { wait_arc_ok: false },
            Op::Cut { to: Point::new(300.0, 0.0), feed: 600.0, thc: false },
            Op::TorchOff,
        ];
        for path_start in [false, true] {
            let mut w = worker(MachineConfig::default());
            w.handle(Cmd::Run { ops: job.clone(), start_at: 0, work_z: 0.0, label: "Job t".into() });
            for _ in 0..5000 {
                w.tick_sim(0.01);
                if w.st.pos[0] > 20.0 {
                    break;
                }
            }
            assert!(w.st.torch && w.st.pos[0] > 0.0, "cutting: {:?} torch {} {:?}", w.st.pos, w.st.torch, w.st.run);
            w.handle(Cmd::Pause);
            w.publish();
            assert!(w.st.paused_cut, "paused mid-cut");
            let x = w.st.pos[0];
            w.handle(if path_start { Cmd::ResumePathStart } else { Cmd::Resume });
            w.publish();
            assert!(!w.st.paused_cut);
            let p = w.program.as_ref().unwrap();
            if path_start {
                assert_eq!(p.idx, 0, "back to the path start");
            } else {
                assert!(matches!(p.ops[p.idx], Op::ZAtLeast { .. }), "up first");
                assert!(matches!(p.ops[p.idx + 1], Op::ProbeMaterial), "then probe again");
                assert!(p.ops[p.idx..].iter().position(|o| matches!(o, Op::TorchOn { .. })).is_some(), "then pierce");
            }
            for _ in 0..20000 {
                w.tick_sim(0.01);
            }
            assert_eq!(w.st.run, RunState::Idle, "finished");
            assert!((w.st.pos[0] - 300.0).abs() < 1e-6 && x < 300.0);
        }
    }

    #[test]
    fn sim_z_never_goes_below_the_lowest_z() {
        let mut cfg = MachineConfig::default();
        cfg.z.soft_min = 5.0;
        let mut w = worker(cfg);
        w.st.pos = [0.0, 0.0, 30.0];
        w.handle(Cmd::Run { ops: vec![Op::Z { height: -10.0, feed: 3000.0 }], start_at: 0, work_z: 0.0, label: "Macro m".into() });
        for _ in 0..500 {
            w.tick_sim(0.01);
        }
        assert!((w.st.pos[2] - 5.0).abs() < 1e-6, "macro / job: {}", w.st.pos[2]);
        w.handle(Cmd::MoveTo { target: [None, None, Some(-20.0)], feed: 3000.0 });
        for _ in 0..500 {
            w.tick_sim(0.01);
        }
        assert!((w.st.pos[2] - 5.0).abs() < 1e-6, "go-to: {}", w.st.pos[2]);
    }

    #[test]
    fn sim_macro_sets_and_tests_my_switch() {
        use mp_core::config::{LogicVar, MacroStep, WarningScreen};
        let mut cfg = MachineConfig::default();
        cfg.vars.push(LogicVar { name: "Flag".into(), start_on: false });
        cfg.warnings.push(WarningScreen { title: "Flag was on".into(), ..Default::default() });
        let mut w = worker(cfg.clone());
        let steps = [MacroStep::SetVar(0, true), MacroStep::If(InSrc::Var(0), true), MacroStep::Warn(0), MacroStep::EndIf];
        let mut ops = vec![];
        mp_core::toolpath::macro_ops(&steps, &cfg, 0.0, Point::default(), &mut ops);
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Macro m".into() });
        for _ in 0..50 {
            w.tick_sim(0.01);
        }
        assert_eq!(w.st.vars, vec![true]);
        assert_eq!(w.st.warn_seq, 1, "the IF on my switch ran its step");
    }

    #[test]
    fn sim_rule_on_input_while_moving() {
        use mp_core::config::{Rule, WarningScreen};
        for own in [InputMode::Unused, InputMode::Stop] {
            let mut cfg = MachineConfig::default();
            cfg.io.in1 = own;
            cfg.warnings.push(WarningScreen { title: "Input 1".into(), ..Default::default() });
            cfg.rules = vec![Rule {
                name: "Input 1 while moving".into(),
                when: Cond::Group {
                    any: false,
                    not: false,
                    items: vec![Cond::State { state: MachState::Moving, is: true }, Cond::Input { src: InSrc::Controller(6), on: true }],
                },
                actions: vec![RuleAction::Stop, RuleAction::Warn(0)],
                ..Default::default()
            }];
            let mut w = worker(cfg);
            let tick = |w: &mut Worker, n: usize| {
                for _ in 0..n {
                    w.tick_sim(0.01);
                    w.tick_rules();
                    std::thread::sleep(Duration::from_millis(2));
                }
            };
            tick(&mut w, 2);
            let job = vec![Op::Cut { to: Point::new(300.0, 0.0), feed: 600.0, thc: false }];
            w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
            tick(&mut w, 10);
            assert_eq!(w.st.run, RunState::Running, "{own:?}");
            w.handle(Cmd::SimInput { n: 6, on: true });
            tick(&mut w, 2);
            assert_eq!(w.st.run, RunState::Idle, "{own:?}: stopped");
            assert_eq!(w.st.warn_seq, 1, "{own:?}: the warning showed while it was moving");
        }
    }

    /// Limit switches on both ends: one closing stops a jog and blocks moves
    /// further onto it (not away); the expander input backs it up; "Measure
    /// the travel" finds the simulated switches 5 mm past the soft limits.
    #[test]
    fn sim_limit_switches_both_ends_and_measure_travel() {
        use mp_core::config::LimitEnd;
        let mut cfg = MachineConfig::default();
        cfg.x.soft_min = 0.0;
        cfg.x.soft_max = 300.0;
        cfg.y.soft_min = 0.0;
        cfg.y.soft_max = 200.0;
        cfg.soft_limits = true;
        cfg.expander.enabled = true;
        cfg.expander.port = "SIM".into();
        cfg.expander.inputs[0].mode = ExpInMode::Show;
        cfg.limits.enabled = true;
        cfg.x.homing_speed = 6000.0;
        cfg.y.homing_speed = 6000.0;
        // X+ on expander input 2 (a backup input set too is ignored).
        cfg.limits.ends[1] = LimitEnd { main: Some(InSrc::Expander(2)), backup: Some(InSrc::Controller(6)) };
        cfg.limits.ends[0].main = Some(InSrc::Controller(7));
        cfg.limits.ends[2].main = Some(InSrc::Expander(3));
        cfg.homing.dual_y = true;
        cfg.homing.y2_input = 6;
        cfg.limits.ends[5].main = Some(InSrc::Expander(4)); // Y2+ only
        let mut w = worker(cfg);
        let tick = |w: &mut Worker, n: usize| {
            for _ in 0..n {
                w.tick_sim(0.01);
                w.tick_exp();
                w.tick_limits();
            }
        };
        w.st.pos = [100.0, 100.0, 30.0];
        tick(&mut w, 2);
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 3000.0 });
        tick(&mut w, 5);
        assert_eq!(w.st.run, RunState::Jogging);
        w.handle(Cmd::SimInput { n: 6, on: true });
        tick(&mut w, 2);
        assert!(!w.st.limits[1], "the old backup input does nothing");
        assert_eq!(w.st.run, RunState::Jogging);
        w.handle(Cmd::SimInput { n: 6, on: false });
        w.handle(Cmd::SimExpInput { n: 2, on: true });
        tick(&mut w, 2);
        assert!(w.st.limits[1], "X+ closed");
        assert_eq!(w.st.run, RunState::Idle, "stopped");
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 3000.0 });
        assert_eq!(w.st.run, RunState::Idle, "no jog further onto X+");
        w.handle(Cmd::MoveTo { target: [Some(250.0), None, None], feed: 3000.0 });
        assert_eq!(w.st.run, RunState::Idle, "no move further onto X+");
        w.handle(Cmd::Run { ops: vec![Op::Dwell { ms: 1 }], start_at: 0, work_z: 0.0, label: "Job x".into() });
        assert_eq!(w.st.run, RunState::Idle, "no job while a limit is closed");
        w.handle(Cmd::JogStart { dir: [-1.0, 0.0, 0.0], feed: 3000.0 });
        assert_eq!(w.st.run, RunState::Jogging, "away from it is fine");
        w.handle(Cmd::JogStop);
        w.handle(Cmd::SimExpInput { n: 2, on: false });
        tick(&mut w, 2);
        assert!(!w.st.limits[1]);

        // Not homed: refused (it would not know which end is which).
        w.handle(Cmd::MeasureTravel);
        assert!(!w.st.measuring);
        assert!(w.st.measure_err.contains("home"), "{}", w.st.measure_err);
        assert_eq!(w.st.travel_seq, 1);
        w.st.homed_axes = [true, true, true];
        // Measure: X−, X+, Y−, Y+ (Y+ only has the second motor's switch).
        w.handle(Cmd::MeasureTravel);
        assert!(w.st.measuring);
        for _ in 0..20_000 {
            tick(&mut w, 1);
            if !w.st.measuring {
                break;
            }
        }
        assert!(!w.st.measuring, "finished");
        assert_eq!(w.st.measure_err, "", "no error");
        assert_eq!(w.st.travel_seq, 2);
        let [x, y] = w.st.travel;
        let (x0, x1) = x.expect("X measured");
        let (y0, y1) = y.expect("Y measured");
        assert!((x0 + 5.0).abs() < 2.0 && (x1 - 305.0).abs() < 2.0, "X {x0} {x1}");
        assert!((y0 + 5.0).abs() < 2.0 && (y1 - 205.0).abs() < 2.0, "Y {y0} {y1}");
        assert!(!w.st.limits.iter().any(|&l| l), "backed off the last switch");
    }

    /// "First job since power on" AND "Job starting" → a RUN / STOP screen:
    /// the first torch job pauses at the start and waits; the second runs.
    /// A rule switches one of your own switches, another rule reads it.
    #[test]
    fn sim_first_job_asks_and_my_switches() {
        use mp_core::config::{LogicVar, Rule, WarnButtons, WarningScreen};
        let mut cfg = MachineConfig::default();
        cfg.warnings.push(WarningScreen { title: "Check".into(), buttons: WarnButtons::RunStop, show_material: true, ..Default::default() });
        cfg.warnings.push(WarningScreen { title: "Switch on".into(), ..Default::default() });
        cfg.vars.push(LogicVar { name: "Seen input 2".into(), start_on: false });
        let all = |items| Cond::Group { any: false, not: false, items };
        cfg.rules = vec![
            Rule {
                name: "Check".into(),
                when: all(vec![Cond::State { state: MachState::FirstJob, is: true }, Cond::State { state: MachState::Starting, is: true }]),
                actions: vec![RuleAction::Warn(0)],
                ..Default::default()
            },
            Rule { name: "Remember".into(), when: all(vec![Cond::Input { src: InSrc::Controller(7), on: true }]), actions: vec![RuleAction::SetVar { n: 0, on: true }], ..Default::default() },
            Rule { name: "Tell".into(), when: all(vec![Cond::Var { n: 0, on: true }]), actions: vec![RuleAction::Warn(1)], ..Default::default() },
        ];
        let mut w = worker(cfg);
        let tick = |w: &mut Worker, n: usize| {
            for _ in 0..n {
                w.tick_sim(0.01);
                w.tick_rules();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        tick(&mut w, 2);
        let job = vec![Op::TorchOn { wait_arc_ok: false }, Op::Cut { to: Point::new(5.0, 0.0), feed: 600.0, thc: false }, Op::TorchOff];
        w.handle(Cmd::Run { ops: job.clone(), start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Paused, "waits for RUN / STOP");
        assert_eq!((w.st.warn_seq, w.st.warn_idx), (1, 0));
        w.handle(Cmd::Resume); // RUN
        for _ in 0..500 {
            tick(&mut w, 1);
            if w.st.run == RunState::Idle {
                break;
            }
        }
        assert_eq!(w.st.run, RunState::Idle, "ran to the end");
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Running, "second job: no question");
        assert_eq!(w.st.warn_seq, 1);
        w.handle(Cmd::Stop);

        assert_eq!(w.st.vars, vec![false]);
        w.handle(Cmd::SimInput { n: 7, on: true });
        tick(&mut w, 3);
        assert_eq!(w.st.vars, vec![true], "the rule switched it on");
        assert_eq!((w.st.warn_seq, w.st.warn_idx), (2, 1), "and the rule on it fired");
        w.handle(Cmd::SetVar { n: 0, on: false });
        assert_eq!(w.st.vars, vec![false], "by hand");
    }

    /// One switch input for both ends of X: homed, the position says which
    /// end it is (moves away are fine); not homed, either way is let through.
    #[test]
    fn sim_shared_limit_switch_knows_its_end_once_homed() {
        let mut cfg = MachineConfig::default();
        cfg.x.soft_min = 0.0;
        cfg.x.soft_max = 1000.0;
        cfg.limits.ends[0].main = Some(InSrc::Controller(7));
        cfg.limits.ends[1].main = Some(InSrc::Controller(7));
        let mut w = worker(cfg);
        w.st.pos = [990.0, 100.0, 30.0];
        w.tick_limits();
        w.handle(Cmd::SimInput { n: 7, on: true });
        w.tick_limits();
        assert!(w.st.limits[0] && w.st.limits[1], "both ends read closed");
        // Not homed: can't tell, both ways allowed.
        assert_eq!(w.limit_blocks([1.0, 0.0, 0.0]), None);
        assert_eq!(w.limit_blocks([-1.0, 0.0, 0.0]), None);
        // Homed, near X max: it is the X+ switch.
        w.st.homed_axes = [true; 3];
        assert_eq!(w.limit_blocks([1.0, 0.0, 0.0]), Some("X+"));
        assert_eq!(w.limit_blocks([-1.0, 0.0, 0.0]), None, "away from it");
        w.st.pos[0] = 10.0;
        assert_eq!(w.limit_blocks([-1.0, 0.0, 0.0]), Some("X−"));
        assert_eq!(w.limit_blocks([1.0, 0.0, 0.0]), None);
    }

    /// The simulated material probe stops on the plate and reports it.
    #[test]
    fn sim_probe_reports_the_material() {
        let mut w = worker(MachineConfig::default());
        let ops = vec![Op::ProbeMaterial, Op::Z { height: 3.0 + 8.0, feed: 1000.0 }];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 3.0, label: "Probe material".into() });
        for _ in 0..20_000 {
            if !w.tick_sim(0.01) && w.program.is_none() {
                break;
            }
        }
        assert_eq!(w.st.probe_seq, 1);
        assert!((w.st.probe_z - 3.0).abs() < 1e-9);
        assert!((w.st.pos[2] - 11.0).abs() < 1e-6, "then up to travel height");
    }

    #[test]
    fn restart_backs_up_in_the_kerf_and_skips_near_the_end() {
        let cfg = mp_core::config::ThcConfig::default(); // 3 mm back, 500 ms, no pierce delay, skip < 2 mm
        let cut = |x, y| Op::Cut { to: Point::new(x, y), feed: 1000.0, thc: true };
        let ops = vec![
            Op::Rapid(Point::new(0.0, 0.0)),
            Op::Z { height: 3.8, feed: 2000.0 },
            Op::TorchOn { wait_arc_ok: true },
            Op::Dwell { ms: 400 },
            Op::Z { height: 1.5, feed: 2000.0 },
            cut(10.0, 0.0),
            cut(10.0, 20.0),
            Op::TorchOff,
            Op::Z { height: 12.0, feed: 2000.0 },
        ];
        // Lost 1 mm into the second segment: back 1 mm to the corner, then 2 mm along X.
        let Restart::Refire(r, map) = plan_restart(&ops, 6, [10.0, 1.0, 1.5], &cfg) else { panic!() };
        assert_eq!(
            r[..9],
            [
                Op::Cut { to: Point::new(10.0, 0.0), feed: 1000.0, thc: false },
                Op::Cut { to: Point::new(8.0, 0.0), feed: 1000.0, thc: false },
                Op::Z { height: 3.8, feed: 2000.0 },
                Op::Dwell { ms: 500 },
                Op::TorchOn { wait_arc_ok: true },
                Op::Z { height: 1.5, feed: 2000.0 },
                cut(10.0, 0.0),
                cut(10.0, 1.0),
                cut(10.0, 20.0),
            ],
            "no pierce delay: it starts in the kerf"
        );
        assert_eq!(map[..8], [6; 8]);
        assert_eq!(map[8..], [6, 7, 8]);
        // 1 mm before the end: no restart, carry on from the torch off.
        assert_eq!(plan_restart(&ops, 6, [10.0, 19.0, 1.5], &cfg), Restart::Skip(7));
        // Not cutting: nothing to restart.
        assert_eq!(plan_restart(&ops, 8, [10.0, 20.0, 12.0], &cfg), Restart::No);
    }

    /// On the controller, waits are timed by PlasmLogic between chunks: the torch-on
    /// of a Plasma Interface torch (an immediate command) can never go out
    /// while a "before firing" wait is still running.
    #[test]
    fn hw_waits_split_the_fire_sequence() {
        let mut cfg = MachineConfig::default();
        cfg.thc.interface_enabled = true;
        cfg.thc.plasma_start_rs485 = true;
        let ops = vec![
            Op::Z { height: 3.0, feed: 1000.0 },
            Op::Output { n: 2, on: true },
            Op::Dwell { ms: 500 },
            Op::TorchOn { wait_arc_ok: false },
            Op::Dwell { ms: 200 },
            Op::Z { height: 1.5, feed: 1000.0 },
            Op::Cut { to: Point::new(50.0, 0.0), feed: 1000.0, thc: false },
        ];
        let mut d = StockDriver::new(mp_device::sim::SimController::new(), cfg);
        let n = ops.len();
        let mut job = HwJob::new("t".into(), ops.clone(), ops, (0..n).collect(), 0.0);
        let codes = |job: &HwJob| job.cmds.iter().map(|c| c.0.request().cmd).collect::<Vec<_>>();
        compile_chunk(&mut d, &mut job, [0.0; 3]);
        assert_eq!(job.next_op, 2, "first chunk stops at the before-fire wait");
        assert!(!codes(&job).contains(&0xCF), "torch not in the chunk before the wait: {:x?}", codes(&job));
        assert!(codes(&job).contains(&0x13), "output 2 before the wait");
        job.next_op += 1;
        compile_chunk(&mut d, &mut job, [0.0, 0.0, 3.0]);
        assert_eq!(codes(&job), vec![0xCF], "then only the torch, up to the pierce delay");
        assert_eq!(job.next_op, 4);
        job.next_op += 1;
        compile_chunk(&mut d, &mut job, [0.0, 0.0, 3.0]);
        assert_eq!(job.next_op, n, "then the cut");
        assert!(!codes(&job).contains(&0x0A), "no controller dwell commands");
    }

    /// THC on the controller: height-controlled cuts are queued in short
    /// pieces at one speed (no braking between them), and each piece takes
    /// the Z correction, limited so X/Y keep setting the speed.
    #[test]
    fn hw_thc_cuts_go_out_in_short_pieces_that_take_the_correction() {
        let mut cfg = MachineConfig::default();
        cfg.thc.interface_enabled = true;
        cfg.z.soft_max = 20.0;
        let d = StockDriver::new(mp_device::sim::SimController::new(), cfg.clone());
        let ops = vec![
            Op::Cut { to: Point::new(100.0, 0.0), feed: 2400.0, thc: true },
            Op::Cut { to: Point::new(102.0, 0.0), feed: 2400.0, thc: false },
        ];
        let cmds = d.compile([0.0, 0.0, 1.5], &ops, 0);
        let thc: Vec<_> = cmds.iter().filter(|c| c.1 == 0).collect();
        // 40 mm/s × 40 ms = 1.6 mm pieces → ~63 of them.
        assert!(thc.len() >= 60, "{} pieces", thc.len());
        let speeds: Vec<u16> = thc.iter().filter_map(|c| match c.0 {
            Command::MoveTo { speed, .. } => Some(speed),
            _ => None,
        }).collect();
        let cruise = *speeds.iter().max().unwrap();
        // At cruise from piece to piece; braking only in the last few mm
        // before the stop at the end of the run-on.
        let first = speeds.iter().position(|&s| s == cruise).unwrap();
        let last = speeds.iter().rposition(|&s| s == cruise).unwrap();
        assert!(speeds[first..=last].iter().all(|&s| s == cruise), "no braking between THC pieces: {speeds:?}");
        assert!(speeds.len() - last < 10, "brakes only near the end: {speeds:?}");
        assert!(speeds[last..].windows(2).all(|w| w[1] <= w[0]));
        assert_eq!(cmds.iter().filter(|c| c.1 == 1).count() >= 1, true);

        // Correction: +1 mm, but at most half the piece's XY steps per piece.
        let kin = d.kin();
        let a = kin.steps([10.0, 0.0, 1.5]);
        let b = kin.steps([11.6, 0.0, 1.5]);
        let up = thc_piece_z(&kin, b, Some(a), Some(a[2]), Some(1.0), (-50.0, 100.0));
        let xy = b[0] - a[0];
        assert_eq!(up - a[2], xy / 2, "limited to half the XY steps");
        // First piece of a cut: no previous Z, takes the offset straight.
        assert_eq!(thc_piece_z(&kin, b, Some(a), None, Some(0.5), (-50.0, 100.0)), kin.steps([11.6, 0.0, 2.0])[2]);
        // Run-on piece: keeps the last Z.
        assert_eq!(thc_piece_z(&kin, b, Some(a), Some(a[2] + 30), None, (-50.0, 100.0)), a[2] + 30);
        // Soft limit.
        assert_eq!(thc_piece_z(&kin, b, Some(a), None, Some(-5.0), (0.0, 100.0)), kin.steps([11.6, 0.0, 0.0])[2]);
    }

    /// Simulated arc loss with auto restart: it backs up, re-fires and
    /// finishes; past the per-contour limit it pauses instead.
    #[test]
    fn sim_arc_auto_restart_and_its_limit() {
        let mut cfg = MachineConfig::default();
        cfg.thc.arc_auto_restart = true;
        cfg.thc.restart_max_per_path = 1;
        cfg.thc.restart_delay_ms = 0;
        let mut w = worker(cfg);
        let ops = vec![
            Op::PathStart { index: 0 },
            Op::Rapid(Point::new(0.0, 0.0)),
            Op::Z { height: 3.0, feed: 2000.0 },
            Op::TorchOn { wait_arc_ok: false },
            Op::Z { height: 1.5, feed: 2000.0 },
            Op::Cut { to: Point::new(200.0, 0.0), feed: 1200.0, thc: false },
            Op::TorchOff,
        ];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Job t".into() });
        let run_until = |w: &mut Worker, x: f64| {
            for _ in 0..100_000 {
                w.tick_sim(0.005);
                if w.st.pos[0] >= x || w.program.is_none() {
                    break;
                }
            }
        };
        run_until(&mut w, 50.0);
        let x0 = w.st.pos[0];
        w.handle(Cmd::SimArcLoss);
        assert_eq!(w.st.run, RunState::Running, "restarted, not paused");
        assert!(!w.st.torch, "torch off while backing up");
        for _ in 0..20 {
            w.tick_sim(0.005);
        }
        assert!(w.st.pos[0] < x0 - 0.1, "backs up along the cut");
        assert!(!w.st.torch, "still off while backing up");
        run_until(&mut w, 100.0);
        assert!(w.st.torch, "re-fired");
        w.handle(Cmd::SimArcLoss);
        assert_eq!(w.st.run, RunState::Paused, "second loss on the same contour: paused");
        assert_eq!(w.st.notice_seq, 1, "and a warning shows");
        assert_eq!(w.st.notice.1, ARC_LOST_TEXT);
    }

    /// Arc lost with auto restart off: a warning shows (and the job pauses).
    #[test]
    fn sim_arc_loss_without_restart_warns() {
        let mut cfg = MachineConfig::default();
        cfg.thc.arc_auto_restart = false;
        cfg.io.arc_loss_pause = true;
        let mut w = worker(cfg);
        let ops = vec![Op::TorchOn { wait_arc_ok: false }, Op::Cut { to: Point::new(200.0, 0.0), feed: 1200.0, thc: false }, Op::TorchOff];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Job t".into() });
        for _ in 0..200 {
            w.tick_sim(0.005);
        }
        w.handle(Cmd::SimArcLoss);
        assert_eq!(w.st.run, RunState::Paused);
        assert_eq!(w.st.notice_seq, 1);
        assert_eq!(w.st.notice.0, "Arc lost");
    }

    /// THC: a new target mid-cut is used at once; 0 V takes it from the arc
    /// again and reports it (the card puts it in the box).
    #[test]
    fn sim_thc_target_changes_mid_cut() {
        let mut cfg = MachineConfig::default();
        cfg.thc.enabled = true;
        cfg.thc.interface_enabled = true;
        let mut w = worker(cfg);
        w.handle(Cmd::ThcTarget(100.0));
        let ops = vec![
            Op::Z { height: 1.5, feed: 2000.0 },
            Op::TorchOn { wait_arc_ok: false },
            Op::Cut { to: Point::new(2000.0, 0.0), feed: 1000.0, thc: true },
            Op::TorchOff,
        ];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Job t".into() });
        for _ in 0..400 {
            w.tick_sim(0.01);
        }
        assert!(w.st.torch);
        assert_eq!(w.thc_target, 100.0);
        w.handle(Cmd::ThcTarget(110.0));
        assert_eq!(w.thc_target, 110.0, "used now, not from the next cut");
        let seen = w.st.thc_learned.1;
        w.handle(Cmd::ThcTarget(0.0));
        for _ in 0..600 {
            w.tick_sim(0.01);
        }
        assert!(w.st.thc_learned.1 > seen, "learned from the arc");
        assert!(w.thc_target > 0.0);
        assert_eq!(w.thc_target, w.st.thc_learned.0);
    }

    #[test]
    fn sim_limit_switch_stops_a_job() {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = true;
        let mut w = worker(cfg);
        let ops = vec![Op::Cut { to: Point::new(400.0, 0.0), feed: 1000.0, thc: false }];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "t".into() });
        w.tick_sim(0.01);
        assert_eq!(w.st.run, RunState::Running);
        w.tick_limits();
        w.handle(Cmd::SimInput { n: 0, on: true }); // Home X closes: the X− limit (home side)
        w.tick_limits();
        assert_eq!(w.st.run, RunState::Idle);
        assert!(w.program.is_none());
    }

    #[test]
    fn a_job_starts_with_the_torch_off() {
        let mut w = worker(MachineConfig::default());
        w.handle(Cmd::Output { n: TORCH, on: true });
        assert!(w.st.torch);
        let job = vec![Op::Rapid(Point::new(10.0, 0.0))];
        w.handle(Cmd::Run { ops: job, start_at: 0, work_z: 0.0, label: "Job t".into() });
        assert_eq!(w.st.run, RunState::Running);
        assert!(!w.st.torch, "torch switched off at the start");
    }

    /// One input wired to both X ends, machine not homed: the end it closed
    /// on while jogging stays blocked that way, the other way is free.
    #[test]
    fn a_shared_switch_blocks_the_way_it_was_hit() {
        let mut cfg = MachineConfig::default();
        cfg.limits.ends[0].main = Some(InSrc::Controller(7));
        cfg.limits.ends[1].main = Some(InSrc::Controller(7));
        let mut w = worker(cfg);
        let tick = |w: &mut Worker, n: usize| {
            for _ in 0..n {
                w.tick_sim(0.01);
                w.tick_limits();
            }
        };
        w.st.pos = [100.0, 100.0, 30.0];
        tick(&mut w, 2);
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 3000.0 });
        tick(&mut w, 3);
        w.handle(Cmd::SimInput { n: 7, on: true });
        tick(&mut w, 1);
        assert_eq!(w.st.run, RunState::Idle, "stopped on the switch");
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 3000.0 });
        assert_eq!(w.st.run, RunState::Idle, "not further onto it");
        w.handle(Cmd::MoveTo { target: [Some(500.0), None, None], feed: 3000.0 });
        assert_eq!(w.st.run, RunState::Idle, "no go-to further onto it");
        w.handle(Cmd::JogStart { dir: [-1.0, 0.0, 0.0], feed: 3000.0 });
        assert_eq!(w.st.run, RunState::Jogging, "off it the other way");
        w.handle(Cmd::JogStop);
        w.handle(Cmd::SimInput { n: 7, on: false });
        tick(&mut w, 1);
        assert_eq!(w.limit_dir, [0; 3], "forgotten once open");
    }

    /// Soft limits hold go-to moves on homed axes only; a shift moves the
    /// readout, not the machine.
    #[test]
    fn soft_limits_hold_goto_once_homed_and_shift_moves_the_readout() {
        let mut cfg = MachineConfig::default();
        cfg.x.soft_min = 0.0;
        cfg.x.soft_max = 300.0;
        cfg.soft_limits = true;
        let mut w = worker(cfg);
        w.st.pos = [100.0, 100.0, 0.0];
        w.handle(Cmd::MoveTo { target: [Some(400.0), None, None], feed: 3000.0 });
        assert_eq!(w.target.map(|t| t.0[0]), Some(400.0), "not homed: not held");
        w.handle(Cmd::Stop);
        w.st.run = RunState::Idle;
        w.st.homed_axes = [true; 3];
        w.handle(Cmd::MoveTo { target: [Some(400.0), None, None], feed: 3000.0 });
        assert_eq!(w.target.map(|t| t.0[0]), Some(300.0), "held at X max");
        w.handle(Cmd::Stop);
        w.st.run = RunState::Idle;
        w.handle(Cmd::ShiftXY { dx: -20.0, dy: 5.0 });
        assert_eq!([w.st.pos[0], w.st.pos[1]], [80.0, 105.0]);
    }

    #[test]
    fn gentle_stop_slows_down_evenly_to_rest() {
        let mut cfg = MachineConfig::default();
        cfg.x.accel = 500.0;
        let feed = 6000.0; // 100 mm/s: 10 mm to stop at 500 mm/s²
        let next = [300.0, 0.0, 0.0];
        let open = ([-1e9; 3], [1e9; 3]);
        let plan = gentle_stop(&cfg, [100.0, 0.0, 0.0], next, feed, open.0, open.1);
        let last = plan.last().unwrap().0[0];
        assert!((last - 310.0).abs() < 0.01, "stops 10 mm on: {last}");
        assert!(plan.windows(2).all(|w| w[1].1 <= w[0].1), "slower every step");
        assert!(plan[0].1 < feed && plan.last().unwrap().1 < 300.0, "{plan:?}");
        // Never past the end (the soft limit).
        let near = gentle_stop(&cfg, [100.0, 0.0, 0.0], next, feed, open.0, [304.0, 1e9, 1e9]);
        assert!(near.iter().all(|(p, _)| p[0] <= 304.0 + 1e-9), "{near:?}");
    }

    fn tilted_map() -> mp_core::heightmap::HeightMap {
        // Plate rises 2 mm from X 0 to X 100, flat along Y.
        let p = mp_core::heightmap::Patch { lo: Point::new(0.0, 0.0), hi: Point::new(100.0, 100.0), nx: 2, ny: 2, z: vec![0.0, 2.0, 0.0, 2.0] };
        mp_core::heightmap::HeightMap { patches: vec![p], made: String::new() }
    }

    /// Height map: the grid is probed in a snake, every plate is recorded,
    /// and the map made from them matches the (uneven) simulated plate.
    #[test]
    fn height_map_grid_probe_records_every_point() {
        use mp_core::heightmap::{HeightMap, Patch};
        let mut w = worker(MachineConfig::default());
        w.handle(Cmd::SimPlate(true));
        w.sim_sheet = crate::thc::SimSheet(7);
        let plan = HeightMap::plan(vec![Patch::new(Point::new(50.0, 50.0), Point::new(350.0, 250.0), 4, 3)], Point::new(0.0, 0.0));
        let mut ops = vec![];
        for (_, _, p) in plan.order() {
            ops.push(Op::ZAtLeast { height: 10.0, feed: 3000.0 });
            ops.push(Op::Rapid(p));
            ops.push(Op::ProbeMaterial);
        }
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Height map".into() });
        for _ in 0..200_000 {
            if !w.tick_sim(0.01) && w.program.is_none() {
                break;
            }
        }
        assert_eq!(w.st.probe_pts.len(), 12);
        let m = plan.fill(&w.st.probe_pts).unwrap();
        for (k, (p, z)) in m.points().into_iter().enumerate() {
            let (z, want) = (z.unwrap(), crate::thc::plate_dz(p.x, p.y) + w.sim_sheet.dz(p.x, p.y));
            assert!((z - want).abs() < 0.041 && (z - want).abs() > 0.0, "point {k}: {z} vs {want}");
        }
        assert!(m.max() - m.min() > 0.5, "the plate is uneven");
    }

    /// A job follows the map (Z rises with the plate along the cut); a
    /// macro does not.
    #[test]
    fn sim_job_follows_the_height_map() {
        let mut w = worker(MachineConfig::default());
        w.handle(Cmd::HeightMap(Some(tilted_map())));
        let ops = vec![
            Op::Rapid(Point::new(0.0, 50.0)),
            Op::Z { height: 1.5, feed: 3000.0 },
            Op::Cut { to: Point::new(100.0, 50.0), feed: 3000.0, thc: false },
        ];
        w.handle(Cmd::Run { ops: ops.clone(), start_at: 0, work_z: 0.0, label: "Job t".into() });
        let mut seen = 0;
        for _ in 0..200_000 {
            let busy = w.tick_sim(0.01);
            let p = w.st.pos;
            if w.program.is_some() && p[0] > 1.0 && (p[1] - 50.0).abs() < 1e-6 {
                assert!((p[2] - (1.5 + 0.02 * p[0])).abs() < 0.05, "Z {} at X {}", p[2], p[0]);
                seen += 1;
            }
            if !busy && w.program.is_none() {
                break;
            }
        }
        assert!(seen > 10, "cut was watched ({seen} ticks)");
        assert!((w.st.pos[2] - 3.5).abs() < 1e-6, "ends 1.5 above the plate at X 100: {}", w.st.pos[2]);
        // A macro keeps its heights.
        w.st.pos = [0.0, 50.0, 10.0];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Macro m".into() });
        for _ in 0..200_000 {
            if !w.tick_sim(0.01) && w.program.is_none() {
                break;
            }
        }
        assert!((w.st.pos[2] - 1.5).abs() < 1e-6, "macro Z {}", w.st.pos[2]);
    }

    /// On the controller the cuts go out in short pieces whose Z follows
    /// the map, measured from the plate Z the job's heights start at.
    #[test]
    fn hw_cuts_follow_the_height_map() {
        let mut cfg = MachineConfig::default();
        cfg.z.soft_max = 20.0;
        let mut d = StockDriver::new(mp_device::sim::SimController::new(), cfg);
        let ops = vec![Op::Z { height: 1.5, feed: 2000.0 }, Op::Cut { to: Point::new(100.0, 50.0), feed: 2400.0, thc: false }];
        let zs = |d: &StockDriver<mp_device::sim::SimController>| -> Vec<[f64; 3]> {
            d.compile([0.0, 50.0, 10.0], &ops, 0)
                .iter()
                .filter_map(|c| match c.0 {
                    Command::MoveTo { steps, .. } if c.1 == 1 => Some(d.kin().mm(steps)),
                    _ => None,
                })
                .collect()
        };
        let flat = zs(&d);
        assert!(flat.iter().all(|p| (p[2] - 1.5).abs() < 0.01), "no map: flat");
        d.zmap = Some((tilted_map(), 0.0));
        let pts = zs(&d);
        assert!(pts.len() >= 20, "{} pieces", pts.len());
        for p in &pts {
            assert!((p[2] - (1.5 + 0.02 * p[0])).abs() < 0.01, "Z {} at X {}", p[2], p[0]);
        }
        // Measured from a probe at X 50 (map 1 mm): 1 mm less all along.
        d.zmap = Some((tilted_map(), 1.0));
        let last = *zs(&d).last().unwrap();
        assert!((last[2] - 2.5).abs() < 0.01, "{last:?}");
    }

    /// Z nudge while a job runs: the torch moves at once and later heights
    /// keep it; it ends with the job.
    #[test]
    fn sim_z_nudge_holds_for_the_rest_of_the_job() {
        let mut w = worker(MachineConfig::default());
        let ops = vec![
            Op::Z { height: -10.0, feed: 3000.0 },
            Op::Cut { to: Point::new(200.0, 0.0), feed: 1200.0, thc: false },
            Op::Z { height: -12.0, feed: 3000.0 },
        ];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Job t".into() });
        let mut nudged = false;
        for _ in 0..200_000 {
            let busy = w.tick_sim(0.01);
            if !nudged && w.st.pos[0] > 50.0 {
                w.handle(Cmd::ZNudge(0.4));
                assert!((w.st.pos[2] + 9.6).abs() < 1e-6, "at once: {}", w.st.pos[2]);
                nudged = true;
            }
            if !busy && w.program.is_none() {
                break;
            }
        }
        assert!(nudged);
        assert!((w.st.pos[2] + 11.6).abs() < 1e-6, "later heights keep it: {}", w.st.pos[2]);
        // Not while idle.
        w.handle(Cmd::ZNudge(1.0));
        assert!((w.st.pos[2] + 11.6).abs() < 1e-6);
    }

    /// A probe that would go below the lowest Z (no plate above the slats)
    /// pauses with a warning instead of recording a point.
    #[test]
    fn sim_probe_into_the_slats_pauses_with_a_warning() {
        let mut cfg = MachineConfig::default();
        cfg.z.soft_min = 0.0;
        cfg.z.soft_max = 100.0;
        let mut w = worker(cfg);
        w.st.pos = [0.0, 0.0, 20.0];
        let ops = vec![Op::ProbeMaterial, Op::Z { height: 10.0, feed: 1000.0 }];
        w.handle(Cmd::Run { ops, start_at: 0, work_z: -5.0, label: "Height map".into() });
        for _ in 0..2000 {
            w.tick_sim(0.01);
        }
        assert_eq!(w.st.run, RunState::Paused);
        assert_eq!(w.st.notice.0, "Probe reached the slats");
        assert!(w.st.probe_pts.is_empty() && w.st.probe_seq == 0);
    }

    #[test]
    fn mark_paths_are_told_apart() {
        let ops = vec![
            Op::Z { height: 9.0, feed: 1.0 },
            Op::PathStart { index: 0 },
            Op::Z { height: 1.0, feed: 1.0 },
            Op::Cut { to: Point::new(1.0, 0.0), feed: 1.0, thc: false },
            Op::PathStart { index: 1 },
            Op::TorchOn { wait_arc_ok: false },
            Op::Cut { to: Point::new(2.0, 0.0), feed: 1.0, thc: true },
        ];
        let mut cfg = MachineConfig::default();
        cfg.height_map.scribe_follow = false;
        let m = mark_ops(&ops, &cfg);
        assert_eq!(m, vec![false, true, true, true, false, false, false]);
        assert!((0..ops.len()).all(|i| mark_op(&ops, i, &cfg) == m[i]));
        cfg.height_map.scribe_follow = true;
        assert!(mark_ops(&ops, &cfg).iter().all(|s| !s));
    }

    /// The simulated sheet rises off the slats by a realistic amount, and
    /// differs from start to start.
    #[test]
    fn sim_sheet_is_uneven_but_lies_on_the_slats() {
        for seed in [3u64, 99, 123_456_789] {
            let s = crate::thc::SimSheet(seed);
            let zs: Vec<f64> = (0..=24).flat_map(|i| (0..=24).map(move |j| (i as f64 * 100.0, j as f64 * 100.0))).map(|(x, y)| s.dz(x, y)).collect();
            let (lo, hi) = zs.iter().fold((f64::MAX, f64::MIN), |(a, b), &z| (a.min(z), b.max(z)));
            assert!(lo >= 0.0, "never below the slats: {lo}");
            assert!(hi - lo > 0.3 && hi - lo < 6.0, "seed {seed}: spread {}", hi - lo);
            assert!(s.probe_noise(1).abs() <= 0.04);
        }
        assert_ne!(crate::thc::SimSheet(3).dz(500.0, 500.0), crate::thc::SimSheet(99).dz(500.0, 500.0));
        assert_eq!(crate::thc::SimSheet(0).dz(500.0, 500.0), 0.0, "tests: flat");
    }

    /// A hand jog in the simulator runs at the jog speed asked for.
    #[test]
    fn sim_jog_runs_at_the_jog_speed() {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = false;
        let mut w = worker(cfg);
        w.st.pos = [100.0, 100.0, -10.0];
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 2540.0 });
        for _ in 0..100 {
            w.tick_sim(0.01);
        }
        let x0 = w.st.pos[0];
        for _ in 0..100 {
            w.tick_sim(0.01);
        }
        let speed = (w.st.pos[0] - x0) * 60.0;
        eprintln!("sim jog speed {speed:.0} mm/min");
        assert!((speed - 2540.0).abs() < 60.0, "{speed:.0} mm/min");
    }

    /// Adding a second axis mid-jog (diagonal) or changing direction:
    /// the moving axis never stops, the new one ramps in at its
    /// acceleration, on the controller too.
    #[test]
    fn jog_steers_smoothly_between_directions() {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = false;
        let mut w = worker(cfg.clone());
        w.st.pos = [100.0, 100.0, -10.0];
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 2540.0 });
        for _ in 0..200 {
            w.tick_sim(0.01);
        }
        let r = std::f64::consts::FRAC_1_SQRT_2;
        w.handle(Cmd::JogStart { dir: [r, r, 0.0], feed: 2540.0 });
        let mut last = w.sim_jog.0;
        for _ in 0..200 {
            w.tick_sim(0.01);
            let v = w.sim_jog.0;
            assert!(v[0] > 20.0, "X kept moving: {v:?}");
            assert!((v[1] - last[1]).abs() <= cfg.y.accel * 0.01 + 1e-6, "Y ramps in: {last:?} → {v:?}");
            last = v;
        }
        assert!((w.sim_jog.0[1] - 2540.0 / 60.0 * r).abs() < 0.5, "at the diagonal speed: {:?}", w.sim_jog.0);

        // The controller's pieces: speeds change a little at a time.
        let open = ([-1e9; 3], [1e9; 3]);
        let (mut v, mut p) = ([0.0; 3], [0.0; 3]);
        let mut vs = vec![];
        for k in 0..120 {
            let want = if k < 60 { jog_want([1.0, 0.0, 0.0], 2540.0) } else { jog_want([0.0, 1.0, 0.0], 2540.0) };
            (v, p) = jog_advance(&cfg, v, want, p, open.0, open.1, JOG_DT, false);
            vs.push(v);
        }
        let mut d = StockDriver::new(mp_device::sim::SimController::new(), cfg.clone());
        d.set_tracked_position([0.0; 3]);
        let mut j = HwJog { next: [0.0; 3], v: [0.0; 3], dist: 0.0 };
        jog_fill(&mut d, &cfg, &mut j, jog_want([1.0, 0.0, 0.0], 2540.0), open.0, open.1, 3, 0).unwrap();
        assert!(j.next[0] > 0.0 && j.dist > 0.0, "pieces sent: {j:?}");
        for p in vs.windows(2).skip(2) {
            for i in 0..2 {
                let a = [cfg.x.accel, cfg.y.accel][i];
                assert!((p[1][i] - p[0][i]).abs() <= a * JOG_DT + 1e-6, "{:?} → {:?}", p[0], p[1]);
            }
        }
        assert!(vs[119][0].abs() < 0.01 && (vs[119][1] - 2540.0 / 60.0).abs() < 0.01, "turned: {:?}", vs[119]);
    }

    /// A jog toward a soft limit slows down and comes to rest on it.
    #[test]
    fn jog_comes_to_rest_at_the_soft_limit() {
        let mut cfg = MachineConfig::default();
        cfg.soft_limits = true;
        cfg.x.soft_max = 150.0;
        let (lo, hi) = jog_bounds(&cfg, [true; 3], false);
        let (mut v, mut p) = ([0.0; 3], [100.0, 0.0, -10.0]);
        for _ in 0..400 {
            let (nv, to) = jog_advance(&cfg, v, jog_want([1.0, 0.0, 0.0], 6000.0), p, lo, hi, JOG_DT, false);
            assert!(to[0] <= 150.0 + 1e-9);
            v = nv;
            p = to;
        }
        assert!((p[0] - 150.0).abs() < 0.01 && v[0].abs() < 1e-6, "{p:?} {v:?}");
    }

    /// A short tap jogs a fraction of a mm (creep), held it speeds up.
    #[test]
    fn sim_jog_tap_moves_very_little() {
        let mut cfg = MachineConfig::default();
        cfg.home_switches = false;
        let mut w = worker(cfg);
        w.st.pos = [100.0, 100.0, -10.0];
        w.handle(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: 2540.0 });
        for _ in 0..15 {
            w.tick_sim(0.01);
        }
        w.handle(Cmd::JogStop);
        let moved = w.st.pos[0] - 100.0;
        assert!(moved > 0.1 && moved < 1.0, "tap moved {moved:.2} mm");
    }
}
