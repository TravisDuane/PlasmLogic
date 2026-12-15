//! Gamepads and USB controllers: jog with the sticks, and buttons mapped to
//! actions (Settings → Gamepad). Two kinds are read, both loaded from Windows
//! at run time (no extra library):
//!
//! * Xbox / XInput controllers (xinput*.dll).
//! * Any other Windows game controller (winmm.dll joystick API): other
//!   gamepads, joysticks, USB button boxes and pendants.
//!
//! "Listen" in the settings assigns the next button pressed to a row.

use super::App;
use crate::machine::{Cmd, RunState};
use eframe::egui::{self, RichText};
use mp_core::config::{AxisBind, AxisUse, GamepadConfig, OutputMode, PadAction, PadBind, PadSource};
use std::time::{Duration, Instant};

/// Stick travel ignored around the centre (of ±1).
const DEADZONE: f64 = 9000.0 / 32767.0;
/// Triggers count as pressed past this (of 255).
const TRIGGER: u8 = 128;

/// One controller reading, the same for both kinds.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Reading {
    /// Bit n set = button code n is held (see `PadBind`).
    pub held: u64,
    /// Every axis, −1..1 (up / right = +; triggers 0..1). Xbox: left X, left
    /// Y, right X, right Y, LT, RT. Others: X, Y, Z, R, U, V.
    pub axes: [f64; 6],
}

pub const XINPUT_AXES: [&str; 6] = ["Left stick X", "Left stick Y", "Right stick X", "Right stick Y", "LT", "RT"];
pub const GENERIC_AXES: [&str; 6] = ["X", "Y", "Z", "R", "U", "V"];

pub fn axis_name(src: PadSource, a: u8) -> &'static str {
    let names = if src == PadSource::XInput { &XINPUT_AXES } else { &GENERIC_AXES };
    names.get(a as usize).copied().unwrap_or("?")
}

/// Jog direction from the mapped axes: X, Y, Z each −1..1.
fn axis_jog(binds: &[AxisBind], r: &Reading) -> [f64; 3] {
    let mut j = [0.0; 3];
    for b in binds {
        let i = match b.use_ {
            AxisUse::JogX => 0,
            AxisUse::JogY => 1,
            AxisUse::JogZ => 2,
            _ => continue,
        };
        let v = r.axes.get(b.axis as usize).copied().unwrap_or(0.0);
        j[i] = (j[i] + if b.invert { -v } else { v }).clamp(-1.0, 1.0);
    }
    j
}

/// Jog wheel (MPG): which axis it moves, its step, and the head position it
/// has asked for so far (moved to whenever the machine is free).
#[derive(Debug, Default)]
pub struct Wheel {
    /// 0 X, 1 Y, 2 Z.
    pub axis: usize,
    pub step_i: usize,
    pub step: f64,
    /// A wheel is set up (a wheel axis or wheel buttons).
    pub used: bool,
    /// Last wheel-axis value and the part click not moved yet.
    last: Option<f64>,
    frac: f64,
    /// Clicks not turned into a target yet.
    clicks: i64,
    /// Machine position the wheel wants.
    target: Option<[f64; 3]>,
    sent: Option<Instant>,
    /// The separate wheel pendant (Settings → Jog wheel): its last axis
    /// value and part click.
    ext_last: Option<f64>,
    ext_frac: f64,
}

impl Wheel {
    pub fn active(&self) -> bool {
        self.used
    }
    pub fn status(&self) -> String {
        format!("Jog wheel: {} · {} mm per click", ["X", "Y", "Z"][self.axis.min(2)], self.step)
    }
}

// ---------------------------------------------------------------- XInput

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XPad {
    buttons: u16,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XState {
    packet: u32,
    pad: XPad,
}

type XGetState = unsafe extern "system" fn(u32, *mut XState) -> u32;

// ---------------------------------------------------------------- winmm

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct JoyInfoEx {
    size: u32,
    flags: u32,
    x: u32,
    y: u32,
    z: u32,
    r: u32,
    u: u32,
    v: u32,
    buttons: u32,
    button_number: u32,
    pov: u32,
    reserved1: u32,
    reserved2: u32,
}

const JOY_RETURNALL: u32 = 0xFF;
/// sizeof(JOYCAPSA).
const JOYCAPS_SIZE: usize = 404;

type JoyGetPosEx = unsafe extern "system" fn(u32, *mut JoyInfoEx) -> u32;
type JoyGetDevCaps = unsafe extern "system" fn(usize, *mut u8, u32) -> u32;

#[derive(Clone, Copy)]
struct Winmm {
    pos: JoyGetPosEx,
    caps: JoyGetDevCaps,
}

#[cfg(windows)]
fn proc_from(dlls: &[&[u8]], name: &[u8]) -> Option<*mut std::ffi::c_void> {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(name: *const u8) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }
    for dll in dlls {
        // SAFETY: null-terminated names.
        unsafe {
            let m = LoadLibraryA(dll.as_ptr());
            if m.is_null() {
                continue;
            }
            let f = GetProcAddress(m, name.as_ptr());
            if !f.is_null() {
                return Some(f);
            }
        }
    }
    None
}

#[cfg(windows)]
fn load_xinput() -> Option<XGetState> {
    let f = proc_from(&[b"xinput1_4.dll\0", b"xinput1_3.dll\0", b"xinput9_1_0.dll\0"], b"XInputGetState\0")?;
    // SAFETY: documented XInputGetState signature.
    Some(unsafe { std::mem::transmute::<*mut std::ffi::c_void, XGetState>(f) })
}

#[cfg(windows)]
fn load_winmm() -> Option<Winmm> {
    let pos = proc_from(&[b"winmm.dll\0"], b"joyGetPosEx\0")?;
    let caps = proc_from(&[b"winmm.dll\0"], b"joyGetDevCapsA\0")?;
    // SAFETY: documented joyGetPosEx / joyGetDevCapsA signatures.
    unsafe {
        Some(Winmm {
            pos: std::mem::transmute::<*mut std::ffi::c_void, JoyGetPosEx>(pos),
            caps: std::mem::transmute::<*mut std::ffi::c_void, JoyGetDevCaps>(caps),
        })
    }
}

#[cfg(not(windows))]
fn load_xinput() -> Option<XGetState> {
    None
}

#[cfg(not(windows))]
fn load_winmm() -> Option<Winmm> {
    None
}

impl Winmm {
    fn read(&self, id: u32) -> Option<JoyInfoEx> {
        let mut j = JoyInfoEx { size: std::mem::size_of::<JoyInfoEx>() as u32, flags: JOY_RETURNALL, ..Default::default() };
        // SAFETY: valid out-pointer with its size set.
        (unsafe { (self.pos)(id, &mut j) } == 0).then_some(j)
    }

    fn name(&self, id: u32) -> String {
        let mut buf = [0u8; JOYCAPS_SIZE];
        // SAFETY: buffer of sizeof(JOYCAPSA).
        if unsafe { (self.caps)(id as usize, buf.as_mut_ptr(), JOYCAPS_SIZE as u32) } != 0 {
            return format!("Controller {}", id + 1);
        }
        // WORD wMid, WORD wPid, CHAR szPname[32].
        let name = &buf[4..36];
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let s = String::from_utf8_lossy(&name[..end]).trim().to_string();
        if s.is_empty() { format!("Controller {}", id + 1) } else { s }
    }
}

/// 0..65535 axis → −1..1.
fn axis(v: u32) -> f64 {
    ((v as f64 - 32767.5) / 32767.5).clamp(-1.0, 1.0)
}

fn generic_reading(j: &JoyInfoEx) -> Reading {
    let mut held = j.buttons as u64;
    // Hat: hundredths of a degree clockwise from up, 0xFFFF = centred.
    if j.pov <= 36000 {
        let a = (j.pov as f64 / 100.0).to_radians();
        let (s, c) = (a.sin(), a.cos());
        for (bit, on) in [(32, c > 0.38), (33, s > 0.38), (34, c < -0.38), (35, s < -0.38)] {
            if on {
                held |= 1 << bit;
            }
        }
    }
    // Joystick Y (and the other axes, mostly second sticks) grow downward.
    Reading { held, axes: [axis(j.x), -axis(j.y), -axis(j.z), -axis(j.r), -axis(j.u), -axis(j.v)] }
}

fn xinput_reading(p: &XPad) -> Reading {
    let n = |v: i16| (v as f64 / 32767.0).clamp(-1.0, 1.0);
    let mut held = p.buttons as u64;
    if p.lt > TRIGGER {
        held |= 1 << 16;
    }
    if p.rt > TRIGGER {
        held |= 1 << 17;
    }
    let t = |v: u8| v as f64 / 255.0;
    Reading { held, axes: [n(p.lx), n(p.ly), n(p.rx), n(p.ry), t(p.lt), t(p.rt)] }
}

/// Name of a button code for this kind of controller.
pub fn button_name(src: PadSource, code: u8) -> String {
    match src {
        PadSource::XInput => match code {
            0 => "D-pad up",
            1 => "D-pad down",
            2 => "D-pad left",
            3 => "D-pad right",
            4 => "Start",
            5 => "Back / View",
            6 => "Left stick click",
            7 => "Right stick click",
            8 => "LB",
            9 => "RB",
            12 => "A",
            13 => "B",
            14 => "X",
            15 => "Y",
            16 => "LT",
            17 => "RT",
            _ => return format!("Button {code}"),
        }
        .to_string(),
        PadSource::Generic => match code {
            0..=31 => format!("Button {}", code + 1),
            32 => "Hat up".into(),
            33 => "Hat right".into(),
            34 => "Hat down".into(),
            35 => "Hat left".into(),
            _ => format!("Code {code}"),
        },
    }
}

pub struct Pad {
    xinput: Option<Option<XGetState>>,
    winmm: Option<Option<Winmm>>,
    /// Controller in use: XInput slot (0–3) or joystick id.
    slot: Option<(PadSource, u32)>,
    pub name: String,
    next_scan: Instant,
    pub reading: Reading,
    prev: u64,
    /// Jog the pad started: direction (unit) and feed [mm/min].
    jog: Option<([f64; 3], f64)>,
    /// When the jog's aim was last sent.
    jog_sent: Instant,
    /// Output held on by "Torch on (hold button)".
    held_out: Option<u8>,
    /// Settings: binding row waiting for a button ("Listen").
    pub listen: Option<usize>,
    /// Generic controllers found by the last `list_generic` (id, name).
    pub found: Vec<(u32, String)>,
}

impl Pad {
    pub fn new() -> Self {
        Self {
            xinput: None,
            winmm: None,
            slot: None,
            name: String::new(),
            next_scan: Instant::now(),
            reading: Reading::default(),
            prev: 0,
            jog: None,
            jog_sent: Instant::now(),
            held_out: None,
            listen: None,
            found: vec![],
        }
    }

    pub fn connected(&self) -> bool {
        self.slot.is_some()
    }

    fn xinput(&mut self) -> Option<XGetState> {
        *self.xinput.get_or_insert_with(load_xinput)
    }

    fn winmm(&mut self) -> Option<Winmm> {
        *self.winmm.get_or_insert_with(load_winmm)
    }

    /// Generic controllers plugged in now (Windows has up to 16 ids).
    pub fn list_generic(&mut self) {
        self.found.clear();
        if let Some(w) = self.winmm() {
            for id in 0..16 {
                if w.read(id).is_some() {
                    self.found.push((id, w.name(id)));
                }
            }
        }
    }

    fn read(&mut self, cfg: &GamepadConfig) -> Option<Reading> {
        // Settings changed the kind or the device: look again.
        if let Some((src, id)) = self.slot {
            if src != cfg.source || (src == PadSource::Generic && cfg.generic_id.is_some_and(|g| g != id)) {
                self.slot = None;
                self.next_scan = Instant::now();
            }
        }
        match cfg.source {
            PadSource::XInput => {
                let get = self.xinput()?;
                let mut st = XState::default();
                if let Some((_, s)) = self.slot {
                    // SAFETY: valid out-pointer; XInput fills the struct.
                    if unsafe { get(s, &mut st) } == 0 {
                        return Some(xinput_reading(&st.pad));
                    }
                    self.slot = None;
                }
                // Looking for a controller is slow when none is plugged in: every 2 s.
                if Instant::now() < self.next_scan {
                    return None;
                }
                self.next_scan = Instant::now() + Duration::from_secs(2);
                for s in 0..4 {
                    // SAFETY: as above.
                    if unsafe { get(s, &mut st) } == 0 {
                        self.slot = Some((PadSource::XInput, s));
                        self.name = format!("Xbox controller {}", s + 1);
                        return Some(xinput_reading(&st.pad));
                    }
                }
                None
            }
            PadSource::Generic => {
                let w = self.winmm()?;
                if let Some((_, id)) = self.slot {
                    if let Some(j) = w.read(id) {
                        return Some(generic_reading(&j));
                    }
                    self.slot = None;
                }
                if Instant::now() < self.next_scan {
                    return None;
                }
                self.next_scan = Instant::now() + Duration::from_secs(2);
                let ids: Vec<u32> = match cfg.generic_id {
                    Some(id) => vec![id],
                    None => (0..16).collect(),
                };
                for id in ids {
                    if let Some(j) = w.read(id) {
                        self.slot = Some((PadSource::Generic, id));
                        self.name = w.name(id);
                        return Some(generic_reading(&j));
                    }
                }
                None
            }
        }
    }
}

/// Wheel axis change → clicks, wrapping round at the ends of the range.
fn wheel_clicks(last: &mut Option<f64>, frac: &mut f64, v: f64, counts: f64) -> i64 {
    let mut out = 0;
    if let Some(l) = *last {
        let counts = counts.max(2.0);
        let mut d = (v - l) * counts / 2.0;
        if d.abs() > counts / 2.0 {
            d -= d.signum() * counts;
        }
        *frac += d;
        let whole = frac.trunc();
        *frac -= whole;
        out = whole as i64;
    }
    *last = Some(v);
    out
}

/// Stick to jog: direction (unit, any angle; within 6° of an axis it
/// snaps onto it, for straight lines) and how far it is pushed past the
/// deadzone, 0..1.
fn stick(x: f64, y: f64) -> ([f64; 2], f64) {
    let r = x.hypot(y).min(1.0);
    if r < DEADZONE {
        return ([0.0, 0.0], 0.0);
    }
    let mut a = y.atan2(x);
    let q = std::f64::consts::FRAC_PI_2;
    let nearest = (a / q).round() * q;
    if (a - nearest).abs() < 6f64.to_radians() {
        a = nearest;
    }
    let (s, c) = a.sin_cos();
    let snap = |v: f64| if v.abs() < 1e-9 { 0.0 } else { v };
    ([snap(c), snap(s)], ((r - DEADZONE) / (1.0 - DEADZONE)).clamp(0.0, 1.0))
}

/// Jog speed from how far the stick is pushed: fine at the start of its
/// travel (squared), never quite nothing.
fn stick_speed(amount: f64) -> f64 {
    (amount * amount).clamp(0.03, 1.0)
}
/// Direction of the jog buttons held.
fn button_jog(binds: &[PadBind], held: u64) -> [i8; 3] {
    let mut d = [0i8; 3];
    for b in binds.iter().filter(|b| b.button < 64 && held & (1 << b.button) != 0) {
        let (axis, s) = match b.action {
            PadAction::JogXPlus => (0, 1),
            PadAction::JogXMinus => (0, -1),
            PadAction::JogYPlus => (1, 1),
            PadAction::JogYMinus => (1, -1),
            PadAction::JogZPlus => (2, 1),
            PadAction::JogZMinus => (2, -1),
            _ => continue,
        };
        d[axis] = (d[axis] + s).clamp(-1, 1);
    }
    d
}

impl App {
    fn stop_pad_jog(&mut self) {
        if self.pad.jog.take().is_some() {
            self.machine.send(Cmd::JogStop);
        }
    }

    /// Poll the controller and act on it (called every frame). While the
    /// settings window is open its (unsaved) gamepad settings are used, so
    /// a new mapping can be tried before saving.
    pub(super) fn gamepad_tick(&mut self, ctx: &egui::Context) {
        let cfg = self.settings.as_ref().map(|d| d.cfg.gamepad.clone()).unwrap_or_else(|| self.cfg.gamepad.clone());
        if self.settings.is_none() {
            self.pad.listen = None;
        }
        if !cfg.enabled {
            self.wheel.used = false;
            self.stop_pad_jog();
            self.pad.listen = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(30));
        let Some(r) = self.pad.read(&cfg) else {
            self.stop_pad_jog();
            self.release_held_output();
            return;
        };
        self.pad.reading = r;
        let pressed = r.held & !self.pad.prev;
        let released = self.pad.prev & !r.held;
        self.pad.prev = r.held;

        // Learning a button for a row in the settings.
        if let Some(row) = self.pad.listen {
            self.stop_pad_jog();
            if pressed != 0 {
                let code = pressed.trailing_zeros() as u8;
                if let Some(d) = &mut self.settings {
                    if let Some(b) = d.cfg.gamepad.binds_mut().get_mut(row) {
                        b.button = code;
                    }
                }
                self.pad.listen = None;
            }
            return;
        }

        for b in cfg.binds().clone() {
            let bit = 1u64.checked_shl(b.button as u32).unwrap_or(0);
            if pressed & bit != 0 {
                self.pad_action(b.action);
            } else if released & bit != 0 && b.action == PadAction::PlasmaHold {
                self.release_held_output();
            }
        }

        // Jog wheel on an axis: every change is clicks (wrapping round at
        // the ends of the axis range).
        self.wheel.used = cfg.axes().iter().any(|b| b.use_ == AxisUse::Wheel)
            || cfg.binds().iter().any(|b| matches!(b.action, PadAction::WheelPlus | PadAction::WheelMinus));
        self.wheel.step = cfg.wheel_steps[self.wheel.step_i.min(2)];
        if let Some(b) = cfg.axes().iter().find(|b| b.use_ == AxisUse::Wheel) {
            let v = r.axes.get(b.axis as usize).copied().unwrap_or(0.0) * if b.invert { -1.0 } else { 1.0 };
            self.wheel.clicks += wheel_clicks(&mut self.wheel.last, &mut self.wheel.frac, v, cfg.wheel_counts);
        } else {
            self.wheel.last = None;
        }

        // Jogging: jog buttons first, else the sticks.
        let buttons = button_jog(cfg.binds(), r.held);
        let (dir, amount) = if buttons != [0, 0, 0] {
            let n = ((buttons[0] as f64).powi(2) + (buttons[1] as f64).powi(2) + (buttons[2] as f64).powi(2)).sqrt();
            ([buttons[0] as f64 / n, buttons[1] as f64 / n, buttons[2] as f64 / n], 1.0)
        } else if cfg.sticks_jog {
            let [jx, jy, jz] = axis_jog(cfg.axes(), &r);
            let (xy, a) = stick(jx, jy);
            if a > 0.0 {
                ([xy[0], xy[1], 0.0], stick_speed(a))
            } else if jz.abs() > DEADZONE {
                ([0.0, 0.0, jz.signum()], stick_speed((jz.abs() - DEADZONE) / (1.0 - DEADZONE)))
            } else {
                ([0.0; 3], 0.0)
            }
        } else {
            ([0.0; 3], 0.0)
        };
        let can_jog = !self.busy() && !self.st.estop;
        let want = (amount > 0.0 && can_jog).then(|| {
            let full = self.jog_feed(dir[0] == 0.0 && dir[1] == 0.0);
            (dir, full * amount, full)
        });
        match (want, self.pad.jog) {
            (None, Some(_)) => {
                self.machine.send(Cmd::JogStop);
                self.pad.jog = None;
            }
            (Some((dir, feed, full)), last) => {
                // Steer: a new aim when the stick has moved enough (a few
                // degrees, or a few % of the speed), at most every 40 ms.
                // The machine bends smoothly toward each one.
                let changed = match last {
                    None => true,
                    Some((d, f)) => {
                        let dot = d[0] * dir[0] + d[1] * dir[1] + d[2] * dir[2];
                        dot < 2f64.to_radians().cos() || (f - feed).abs() > 0.03 * full
                    }
                };
                if changed && (last.is_none() || self.pad.jog_sent.elapsed() >= Duration::from_millis(40)) {
                    self.machine.send(Cmd::JogStart { dir, feed });
                    self.pad.jog = Some((dir, feed));
                    self.pad.jog_sent = Instant::now();
                }
            }
            (None, None) => {}
        }
    }

    /// The jog wheel pendant on its own controller (Settings → Jog wheel).
    /// Runs after `gamepad_tick`; adds its clicks to the same wheel.
    pub(super) fn jog_wheel_tick(&mut self, ctx: &egui::Context) {
        let (w, g) = match &self.settings {
            Some(d) => (d.cfg.jog_wheel.clone(), d.cfg.gamepad.clone()),
            None => (self.cfg.jog_wheel.clone(), self.cfg.gamepad.clone()),
        };
        if self.settings.is_none() {
            self.wheel_pad.listen = None;
        }
        if !w.enabled {
            self.wheel.ext_last = None;
            self.wheel_pad.listen = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(30));
        let pc = GamepadConfig { enabled: true, source: PadSource::Generic, generic_id: w.device, ..Default::default() };
        let Some(r) = self.wheel_pad.read(&pc) else {
            self.wheel.ext_last = None;
            return;
        };
        self.wheel_pad.reading = r;
        let pressed = r.held & !self.wheel_pad.prev;
        self.wheel_pad.prev = r.held;
        self.wheel.used = true;
        if !g.enabled {
            self.wheel.step = g.wheel_steps[self.wheel.step_i.min(2)];
        }
        // Learning a button for a row in the settings.
        if let Some(row) = self.wheel_pad.listen {
            if pressed != 0 {
                let code = pressed.trailing_zeros() as u8;
                if let Some(d) = &mut self.settings {
                    if let Some(b) = d.cfg.jog_wheel.buttons.get_mut(row) {
                        *b = code;
                    }
                }
                self.wheel_pad.listen = None;
            }
            return;
        }
        for i in 0..w.buttons.len() {
            let Some(b) = w.button(i) else { continue };
            if pressed & 1u64.checked_shl(b as u32).unwrap_or(0) == 0 {
                continue;
            }
            match i {
                0 => self.wheel.clicks += 1,
                1 => self.wheel.clicks -= 1,
                2 => self.pad_action(PadAction::WheelAxisX),
                3 => self.pad_action(PadAction::WheelAxisY),
                4 => self.pad_action(PadAction::WheelAxisZ),
                _ => self.pad_action(PadAction::WheelStep),
            }
        }
        if let Some(a) = w.axis {
            let v = r.axes.get(a as usize).copied().unwrap_or(0.0) * if w.invert { -1.0 } else { 1.0 };
            self.wheel.clicks += wheel_clicks(&mut self.wheel.ext_last, &mut self.wheel.ext_frac, v, g.wheel_counts);
        } else {
            self.wheel.ext_last = None;
        }
    }

    /// Jog wheel: clicks move the wheel's target; the head goes there in
    /// one move whenever the machine is free (clicks while it moves add up).
    pub(super) fn wheel_tick(&mut self) {
        let clicks = std::mem::take(&mut self.wheel.clicks);
        let free = !self.busy() && !self.st.estop && self.st.run == RunState::Idle;
        if clicks != 0 {
            if self.st.estop || self.busy() {
                return; // a job or homing: the wheel does nothing
            }
            let a = self.wheel.axis.min(2);
            let mut t = self.wheel.target.unwrap_or(self.st.pos);
            t[a] += clicks as f64 * self.wheel.step;
            self.wheel.target = Some(t);
        }
        let Some(t) = self.wheel.target else { return };
        let at = (0..3).all(|i| (t[i] - self.st.pos[i]).abs() < 1e-3);
        let recently = self.wheel.sent.is_some_and(|s| s.elapsed() < Duration::from_millis(150));
        if at && free && !recently {
            self.wheel.target = None;
            return;
        }
        if free && !recently && !at {
            let a = self.wheel.axis.min(2);
            let mut target = [None; 3];
            for i in 0..3 {
                if (t[i] - self.st.pos[i]).abs() >= 1e-3 || i == a {
                    target[i] = Some(t[i]);
                }
            }
            let feed = self.jog_feed(a == 2);
            self.machine.send(Cmd::MoveTo { target, feed });
            self.wheel.sent = Some(Instant::now());
        }
    }

    fn release_held_output(&mut self) {
        if let Some(n) = self.pad.held_out.take() {
            self.machine.send(Cmd::Output { n, on: false });
        }
    }

    /// Output the plasma is switched on (the first set to "Plasma on/off"; OUT1).
    pub(super) fn plasma_output(&self) -> u8 {
        if !self.cfg.thc.torch_via_rs485() && self.cfg.io.out1 != OutputMode::PlasmaOnOff && self.cfg.io.out2 == OutputMode::PlasmaOnOff {
            2
        } else {
            crate::machine::TORCH
        }
    }

    fn output_on(&self, n: u8) -> bool {
        match n {
            crate::machine::TORCH => self.st.torch,
            1 => self.st.out1,
            _ => self.st.out2,
        }
    }

    /// A mapped button was pressed.
    pub(super) fn pad_action(&mut self, a: PadAction) {
        let idle = !self.busy() && !self.st.estop;
        let toggle = |app: &mut App, n: u8, what: &str| {
            if !idle {
                return;
            }
            let on = !app.output_on(n);
            app.machine.send(Cmd::Output { n, on });
            app.toast(format!("{what} {}", if on { "ON" } else { "off" }));
        };
        match a {
            PadAction::Stop => {
                self.machine.send(Cmd::Stop);
                self.flash("stop");
                self.pad.jog = None;
                self.jog_held = None;
                self.release_held_output();
            }
            PadAction::PauseResume => match self.st.run {
                RunState::Running | RunState::Homing => {
                    self.machine.send(Cmd::Pause);
                    self.flash("pause");
                }
                RunState::Paused => self.resume(),
                _ => {}
            },
            PadAction::Start | PadAction::StartPause => match self.st.run {
                RunState::Paused => self.resume(),
                RunState::Running | RunState::Homing if a == PadAction::StartPause => {
                    self.machine.send(Cmd::Pause);
                    self.flash("pause");
                }
                RunState::Idle if self.job.is_some() && !self.st.estop => self.start_job(),
                _ => {}
            },
            PadAction::PlasmaToggle => {
                let n = self.plasma_output();
                toggle(self, n, "Torch");
            }
            PadAction::PlasmaHold => {
                if idle && self.pad.held_out.is_none() {
                    let n = self.plasma_output();
                    self.machine.send(Cmd::Output { n, on: true });
                    self.pad.held_out = Some(n);
                }
            }
            PadAction::Out1Toggle => toggle(self, 1, "Output 1"),
            PadAction::Out2Toggle => toggle(self, 2, "Output 2"),
            PadAction::ScribeToggle => {
                let n = self.cfg.io.marker_output();
                toggle(self, n, "Scriber");
            }
            PadAction::MarkerToggle => match self.cfg.io.pen_output() {
                Some(n) => toggle(self, n, "Marker"),
                None => self.toast("No output set to Marker (Settings → I/O & macros)"),
            },
            PadAction::JogFaster | PadAction::JogSlower => {
                let d = if a == PadAction::JogFaster { 10.0 } else { -10.0 };
                self.jog_pct = ((self.jog_pct / 10.0).round() * 10.0 + d).clamp(10.0, 100.0);
                self.toast(format!("Jog speed {:.0} %", self.jog_pct));
                // A jog already running picks up the new speed.
                self.pad.jog = None;
            }
            PadAction::HomeAll if idle => self.home(&[]),
            PadAction::GoToZero if idle => {
                let [x, y, _] = self.work_offset;
                self.move_tool_to(mp_core::geom::Point::new(x, y));
            }
            PadAction::SetZeroXY if idle => {
                self.zero_xy_at_tool();
                self.toast("Work zero X/Y set here");
            }
            PadAction::Unlock => self.machine.send(Cmd::Unlock),
            PadAction::Macro(i) if idle => self.run_macro(i),
            PadAction::ExpToggle(n) => {
                let on = !self.st.exp.outputs & (1u32 << (n.clamp(1, 32) - 1)) != 0;
                self.machine.send(Cmd::ExpOutput { n, on });
                self.toast(format!("{} {}", self.cfg.expander.out_name(n), if on { "ON" } else { "off" }));
            }
            PadAction::WheelPlus => self.wheel.clicks += 1,
            PadAction::WheelMinus => self.wheel.clicks -= 1,
            PadAction::WheelAxisX | PadAction::WheelAxisY | PadAction::WheelAxisZ => {
                self.wheel.axis = match a {
                    PadAction::WheelAxisX => 0,
                    PadAction::WheelAxisY => 1,
                    _ => 2,
                };
                self.wheel.target = None;
                let s = self.wheel.status();
                self.toast(s);
            }
            PadAction::WheelStep => {
                self.wheel.step_i = (self.wheel.step_i + 1) % 3;
                self.wheel.step = self.cfg.gamepad.wheel_steps[self.wheel.step_i];
                let s = self.wheel.status();
                self.toast(s);
            }
            PadAction::FKey(n) if idle => self.run_fkey(n as usize),
            // Jogs are handled while held; the rest need the machine idle.
            _ => {}
        }
    }
}

/// Settings → Gamepad page.
pub(super) fn settings_page(ui: &mut egui::Ui, c: &mut mp_core::config::MachineConfig, pad: &mut Pad) {
    use super::theme;
    let note = |ui: &mut egui::Ui, t: &str| {
        ui.label(RichText::new(t).small().color(theme::MUTED()));
    };
    ui.checkbox(&mut c.gamepad.enabled, "Use a gamepad / USB controller").on_hover_text(
        "Jog with the sticks and use the buttons below. While this window is open the settings here are used live, \
         so you can try a mapping before saving.",
    );
    let macros: Vec<String> = c.macros.iter().map(|m| m.name.clone()).collect();
    let exp_outs: Vec<String> =
        if c.expander.enabled { (1..=c.expander.outputs.len() as u8).map(|n| c.expander.out_name(n)).collect() } else { vec![] };
    let exp_name = |n: u8| exp_outs.get(n as usize - 1).cloned().unwrap_or(format!("Output {n}"));
    let fx = c.functions.clone();
    let g = &mut c.gamepad;
    ui.add_enabled_ui(g.enabled, |ui| {
        ui.horizontal(|ui| {
            ui.label("Controller");
            ui.selectable_value(&mut g.source, PadSource::XInput, "Xbox (XInput)")
                .on_hover_text("Xbox 360 / One / Series pads and others that work as an Xbox controller");
            ui.selectable_value(&mut g.source, PadSource::Generic, "Other controller / USB device").on_hover_text(
                "Any Windows game controller (it shows in Windows' \"Set up USB game controllers\"): other gamepads, \
                 joysticks, USB button boxes and CNC pendants that appear as a game controller. Up to 32 buttons and a hat.",
            );
        });
        if g.source == PadSource::Generic {
            ui.horizontal(|ui| {
                ui.label("Device");
                let sel = match g.generic_id {
                    None => "First one found".to_string(),
                    Some(id) => pad.found.iter().find(|f| f.0 == id).map(|f| f.1.clone()).unwrap_or(format!("Controller {}", id + 1)),
                };
                let r = egui::ComboBox::from_id_salt("pad_dev").width(240.0).selected_text(sel).show_ui(ui, |ui| {
                    ui.selectable_value(&mut g.generic_id, None, "First one found");
                    for (id, name) in &pad.found {
                        ui.selectable_value(&mut g.generic_id, Some(*id), format!("{} – {name}", id + 1));
                    }
                });
                if r.response.clicked() || pad.found.is_empty() && ui.button("Look for devices").clicked() {
                    pad.list_generic();
                }
            });
            if pad.found.iter().any(|f| f.1.to_lowercase().contains("xbox")) {
                note(ui, "An Xbox pad also shows up here; pick the device you mean, or use \"Xbox (XInput)\" for it.");
            }
        }

        // Live status: which buttons are held now.
        let r = pad.reading;
        let held: Vec<String> = (0..64).filter(|b| r.held & (1u64 << b) != 0).map(|b| button_name(g.source, b as u8)).collect();
        let status = if !pad.connected() {
            "No controller found".to_string()
        } else if held.is_empty() {
            format!("{} connected", pad.name)
        } else {
            format!("{} · held: {}", pad.name, held.join(", "))
        };
        ui.label(RichText::new(status).small().color(if pad.connected() { theme::OK() } else { theme::WARN() }));

        ui.add_space(6.0);
        ui.checkbox(&mut g.sticks_jog, "Axes jog").on_hover_text(
            "The controller axes set to Jog X / Y / Z below jog the machine: 8 directions for X/Y, push further = faster. \
             Jogging stops when you let go.",
        );

        ui.add_space(6.0);
        ui.label(RichText::new("AXES").size(11.5).strong());
        note(
            ui,
            "What each stick / axis does. Move a stick and watch its bar to find it. On most two-stick pads (other controllers) \
             the right stick is Z (across) and R (up/down). Tick \"invert\" if it jogs the wrong way.",
        );
        let src = g.source;
        let mut remove_axis = None;
        egui::Grid::new("pad_axes").num_columns(5).striped(true).show(ui, |ui| {
            for (i, b) in g.axes_mut().iter_mut().enumerate() {
                egui::ComboBox::from_id_salt(("pad_axis", i)).width(120.0).selected_text(axis_name(src, b.axis)).show_ui(ui, |ui| {
                    for a in 0..6u8 {
                        ui.selectable_value(&mut b.axis, a, axis_name(src, a));
                    }
                });
                let v = r.axes.get(b.axis as usize).copied().unwrap_or(0.0);
                ui.add(egui::ProgressBar::new(((v + 1.0) / 2.0) as f32).desired_width(80.0).text(format!("{v:+.2}")));
                egui::ComboBox::from_id_salt(("pad_axis_use", i)).width(130.0).selected_text(b.use_.label()).show_ui(ui, |ui| {
                    for u in AxisUse::ALL {
                        ui.selectable_value(&mut b.use_, u, u.label());
                    }
                });
                ui.checkbox(&mut b.invert, "invert");
                if ui.small_button("✖").on_hover_text("Remove this axis").clicked() {
                    remove_axis = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove_axis {
            g.axes_mut().remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button("+ Add axis").clicked() {
                let next = (0..6u8).find(|a| !g.axes().iter().any(|b| b.axis == *a)).unwrap_or(0);
                g.axes_mut().push(AxisBind { axis: next, use_: AxisUse::Off, invert: false });
            }
            if ui.button("Reset axes").on_hover_text("Left stick X/Y, right stick up/down Z").clicked() {
                let d = GamepadConfig::default();
                *g.axes_mut() = if src == PadSource::XInput { d.xinput_axes } else { d.generic_axes };
            }
        });

        ui.add_space(6.0);
        note(ui, "Jog wheel pendants: Settings → Jog wheel.");

        ui.add_space(8.0);
        ui.label(RichText::new("BUTTONS").size(11.5).strong());
        note(
            ui,
            "Click Listen, then press the button on the controller. A button can do several things; jog buttons jog while held. \
             Plasma and output buttons only work when the machine is idle.",
        );
        let src = g.source;
        let mut remove = None;
        egui::Grid::new("pad_binds").num_columns(3).striped(true).show(ui, |ui| {
            for (i, b) in g.binds_mut().iter_mut().enumerate() {
                let listening = pad.listen == Some(i);
                let held = r.held & 1u64.checked_shl(b.button as u32).unwrap_or(0) != 0;
                let txt = if listening { "Press a button…".to_string() } else { button_name(src, b.button) };
                let txt = if held { RichText::new(txt).color(theme::OK()).strong() } else { RichText::new(txt) };
                if ui
                    .add_sized([150.0, 20.0], egui::Button::selectable(listening, txt))
                    .on_hover_text("Click, then press the button you want for this")
                    .clicked()
                {
                    pad.listen = if listening { None } else { Some(i) };
                }
                let label = match b.action {
                    PadAction::Macro(k) => format!("Macro: {}", macros.get(k).map(String::as_str).unwrap_or("(deleted)")),
                    PadAction::ExpToggle(n) => format!("Expander: {} on/off", exp_name(n.max(1))),
                    PadAction::FKey(n) => format!("F{} key (park / macro)", n + 1),
                    a => a.label().to_string(),
                };
                egui::ComboBox::from_id_salt(("pad_act", i)).width(200.0).selected_text(label).show_ui(ui, |ui| {
                    let cur = b.action;
                    for a in PadAction::ALL.into_iter().filter(|a| a.fitted(&fx) || cur == *a) {
                        ui.selectable_value(&mut b.action, a, a.label());
                    }
                    for (k, m) in macros.iter().enumerate() {
                        ui.selectable_value(&mut b.action, PadAction::Macro(k), format!("Macro: {m}"));
                    }
                    for (k, m) in exp_outs.iter().enumerate() {
                        ui.selectable_value(&mut b.action, PadAction::ExpToggle(k as u8 + 1), format!("Expander: {m} on/off"));
                    }
                    for k in 0..12u8 {
                        ui.selectable_value(&mut b.action, PadAction::FKey(k), format!("F{} key (park / macro)", k + 1));
                    }
                });
                if ui.small_button("✖").on_hover_text("Remove this button").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            g.binds_mut().remove(i);
            pad.listen = None;
        }
        ui.horizontal(|ui| {
            if ui.button("+ Add button").on_hover_text("Add a row, then press the button on the controller").clicked() {
                g.binds_mut().push(PadBind { button: 0, action: PadAction::Stop });
                pad.listen = Some(g.binds().len() - 1);
            }
            if ui.button("Reset to defaults").on_hover_text("The standard mapping for this kind of controller").clicked() {
                let d = GamepadConfig::default();
                *g.binds_mut() = if src == PadSource::XInput { d.xinput } else { d.generic };
                pad.listen = None;
            }
        });
        if g.binds().iter().all(|b| b.action != PadAction::Stop) {
            ui.label(RichText::new("No button is set to STOP – worth having one.").small().color(theme::WARN()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_directions_and_deadzone() {
        let n = |v: f64| v / 32767.0;
        assert_eq!(stick(n(100.0), n(-200.0)).1, 0.0);
        assert_eq!(stick(1.0, 0.0), ([1.0, 0.0], 1.0));
        assert_eq!(stick(0.0, -1.0).0, [0.0, -1.0]);
        let d = stick(n(20000.0), n(20000.0)).0;
        assert!((d[0] - d[1]).abs() < 1e-9 && (d[0].hypot(d[1]) - 1.0).abs() < 1e-9, "{d:?}");
        assert_eq!(stick(n(-30000.0), n(3000.0)).0, [-1.0, 0.0], "snapped onto X");
        let d = stick(n(-20000.0), n(9000.0)).0;
        assert!(d[0] < -0.8 && d[1] > 0.3, "any angle: {d:?}");
        assert!(stick_speed(0.1) < 0.05 && stick_speed(1.0) == 1.0);
    }

    #[test]
    fn generic_hat_and_axes() {
        let mut j = JoyInfoEx { x: 65535, y: 0, r: 32767, pov: 9000, buttons: 0b101, ..Default::default() };
        let r = generic_reading(&j);
        assert_eq!(r.held, 0b101 | 1 << 33, "buttons 1 and 3, hat right");
        assert!(r.axes[0] > 0.99 && r.axes[1] > 0.99, "right and up");
        assert!(r.axes[3].abs() < 0.01);
        j.pov = 0xFFFF;
        assert_eq!(generic_reading(&j).held, 0b101, "hat centred");
        j.pov = 22500; // down-left
        assert_eq!(generic_reading(&j).held >> 32, 0b1100);
    }

    #[test]
    fn mapped_axes_jog() {
        let d = GamepadConfig::default();
        let r = Reading { held: 0, axes: [0.5, -1.0, 0.9, 0.7, 0.0, 0.0] };
        // Xbox defaults: left stick X/Y, right stick Y = Z.
        assert_eq!(axis_jog(&d.xinput_axes, &r), [0.5, -1.0, 0.7]);
        // Re-mapped: right stick X jogs X, inverted.
        let m = [AxisBind { axis: 2, use_: AxisUse::JogX, invert: true }];
        assert_eq!(axis_jog(&m, &r), [-0.9, 0.0, 0.0]);
        // A wheel axis never jogs.
        let w = [AxisBind { axis: 0, use_: AxisUse::Wheel, invert: false }];
        assert_eq!(axis_jog(&w, &r), [0.0; 3]);
    }

    #[test]
    fn jog_buttons_combine() {
        let d = GamepadConfig::default();
        // D-pad up + right.
        assert_eq!(button_jog(&d.xinput, 0b1001), [1, 1, 0]);
        assert_eq!(button_jog(&d.xinput, 1 << 13), [0, 0, 0], "B is STOP, not a jog");
        assert_eq!(button_jog(&d.generic, 1 << 34), [0, -1, 0], "hat down");
    }
}

/// Settings → Jog wheel (beta): a handwheel pendant on its own controller.
pub(super) fn wheel_settings_page(ui: &mut egui::Ui, c: &mut mp_core::config::MachineConfig, wp: &mut Pad) {
    use super::theme;
    use mp_core::config::WHEEL_BUTTONS;
    let note = |ui: &mut egui::Ui, t: &str| {
        ui.label(RichText::new(t).small().color(theme::MUTED()));
    };
    egui::Frame::new()
        .fill(theme::WARN().gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, theme::WARN().gamma_multiply(0.6)))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "BETA. Moves in short steps, not smooth yet.",
                )
                .small(),
            );
        });
    ui.add_space(4.0);
    let w = &mut c.jog_wheel;
    ui.checkbox(&mut w.enabled, "Use a jog wheel (MPG pendant)").on_hover_text(
        "A handwheel pendant that shows up in Windows as a game controller (\"Set up USB game controllers\"). \
         It is read on its own, so it works next to an Xbox pad or gamepad.",
    );
    ui.add_enabled_ui(w.enabled, |ui| {
        ui.horizontal(|ui| {
            ui.label("Device");
            let sel = match w.device {
                None => "First one found".to_string(),
                Some(id) => wp.found.iter().find(|f| f.0 == id).map(|f| f.1.clone()).unwrap_or(format!("Controller {}", id + 1)),
            };
            let r = egui::ComboBox::from_id_salt("wheel_dev").width(240.0).selected_text(sel).show_ui(ui, |ui| {
                ui.selectable_value(&mut w.device, None, "First one found");
                for (id, name) in &wp.found {
                    ui.selectable_value(&mut w.device, Some(*id), format!("{} – {name}", id + 1));
                }
            });
            if r.response.clicked() || wp.found.is_empty() && ui.button("Look for devices").clicked() {
                wp.list_generic();
            }
        });
        if w.device.is_none() {
            note(ui, "Pick the pendant if a gamepad is plugged in too.");
        }
        let r = wp.reading;
        let held: Vec<String> =
            (0..64).filter(|b| r.held & (1u64 << b) != 0).map(|b| button_name(PadSource::Generic, b as u8)).collect();
        let status = if !wp.connected() {
            "No pendant found".to_string()
        } else if held.is_empty() {
            format!("{} connected", wp.name)
        } else {
            format!("{} · held: {}", wp.name, held.join(", "))
        };
        ui.label(RichText::new(status).small().color(if wp.connected() { theme::OK() } else { theme::WARN() }));

        ui.add_space(6.0);
        ui.label(RichText::new("WHEEL").size(11.5).strong());
        ui.horizontal(|ui| {
            ui.label("The wheel is");
            let name = |a: Option<u8>| match a {
                None => "buttons (pulses)".to_string(),
                Some(a) => format!("axis {}", axis_name(PadSource::Generic, a)),
            };
            egui::ComboBox::from_id_salt("wheel_axis").width(150.0).selected_text(name(w.axis)).show_ui(ui, |ui| {
                ui.selectable_value(&mut w.axis, None, name(None));
                for a in 0..6u8 {
                    ui.selectable_value(&mut w.axis, Some(a), name(Some(a)));
                }
            });
            if let Some(a) = w.axis {
                let v = r.axes.get(a as usize).copied().unwrap_or(0.0);
                ui.add(egui::ProgressBar::new(((v + 1.0) / 2.0) as f32).desired_width(80.0).text(format!("{v:+.2}")));
                ui.checkbox(&mut w.invert, "invert");
            }
        })
        .response
        .on_hover_text("Turn the wheel and watch which axis moves; most pendants report the wheel as an axis. Others send a button press per click: pick buttons and set them below.");
        let g = &mut c.gamepad;
        ui.horizontal(|ui| {
            ui.label("Steps per click");
            for s in g.wheel_steps.iter_mut() {
                ui.add(egui::DragValue::new(s).speed(0.01).range(0.001..=50.0).max_decimals(3).suffix(" mm"));
            }
        })
        .response
        .on_hover_text("The three step sizes \"Next step size\" cycles through");
        if w.axis.is_some() {
            ui.horizontal(|ui| {
                ui.label("Wheel axis counts");
                ui.add(egui::DragValue::new(&mut g.wheel_counts).speed(1.0).range(2.0..=65536.0));
            })
            .response
            .on_hover_text("How many clicks the wheel axis goes through from one end of its range to the other (often 256 or 100)");
        }

        ui.add_space(6.0);
        ui.label(RichText::new("BUTTONS").size(11.5).strong());
        note(ui, "Press Listen, then the pendant button.");
        egui::Grid::new("wheel_buttons").num_columns(3).striped(true).show(ui, |ui| {
            for (i, label) in WHEEL_BUTTONS.iter().enumerate() {
                if w.axis.is_some() && i < 2 {
                    continue;
                }
                ui.label(*label);
                let listening = wp.listen == Some(i);
                let text = if listening {
                    "press a button…".to_string()
                } else {
                    w.button(i).map(|b| button_name(PadSource::Generic, b)).unwrap_or("–".into())
                };
                if ui.add(egui::Button::new(text).min_size(egui::vec2(130.0, 0.0))).on_hover_text("Listen: press the pendant button").clicked() {
                    wp.listen = if listening { None } else { Some(i) };
                }
                if ui.small_button("✖").on_hover_text("Not used").clicked() {
                    w.buttons[i] = mp_core::config::WHEEL_NO_BUTTON;
                }
                ui.end_row();
            }
        });
    });
}