//! plasmlogic command line (`plasmlogic <command>`; no command opens the GUI).
//!
//! Hardware access is deliberately read-only until the motion protocol has
//! been verified on a real controller (see docs/PROTOCOL.md).

use mp_core::config::{CutParams, MachineConfig};
use mp_core::geom::{bounds, Point};
use mp_core::{legacy, Job, Op};
use mp_device::command::Command;
use mp_device::driver::{MachineDriver, StockDriver};
use mp_device::sim::SimController;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
plasmlogic – MyPlasm CNC replacement (early preview)

USAGE:
  plasmlogic devices                      list FTDI USB devices
  plasmlogic probe                        connect to \"MyPlasm CNC\", read version/status (read-only)
  plasmlogic import <file> [--scale S]    import DXF/PLT/TAP/2D and summarise
  plasmlogic simulate <file> [--scale S] [--params <store\\par_file>] [--config <machine.toml>]
                                          plan the job and stream it to the simulated controller
  plasmlogic rs485log [--secs N] [--ms M] [--config <machine.toml>]
                                          print what the controller reports from the RS485 plasma
                                          interface as CSV (read-only, nothing moves)
  plasmlogic usblog <usb_log.txt> [--all] [--csv <out.csv>]
                                          decode a USB log of MyPlasmCNC.exe (logging ftd2xx.dll)
";

pub fn main(args: &[String]) -> ExitCode {
    let res = match args.first().map(String::as_str) {
        Some("devices") => devices(),
        Some("probe") => probe(),
        Some("import") => import(&args[1..]).map(|_| ()),
        Some("simulate") => simulate(&args[1..]),
        Some("bench") => bench(&args[1..]),
        Some("hwtest") => hwtest(),
        Some("stoptest") => stoptest(),
        Some("movetest") => movetest(&args[1..]),
        Some("jogtest") => jogtest(&args[1..]),
        Some("rs485log") => rs485log(&args[1..]),
        Some("usblog") => usblog(&args[1..]),
        Some("config") => {
            let p = crate::crash::data_dir().join("machine.toml");
            println!("{}", p.display());
            MachineConfig::load(&p).map(|c| println!("loads OK, allow_hw_motion = {}", c.allow_hw_motion)).map_err(Into::into)
        }
        _ => {
            print!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type R<T> = Result<T, Box<dyn std::error::Error>>;

fn opt<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn usblog(args: &[String]) -> R<()> {
    let file = args.first().ok_or("usblog <usb_log.txt> [--all] [--csv <out.csv>]")?;
    let text = std::fs::read_to_string(file)?;
    if let Some(out) = opt(args, "--csv") {
        std::fs::write(out, crate::usblog::csv(&text))?;
        println!("wrote {out}");
    } else {
        print!("{}", crate::usblog::render(&text, args.iter().any(|a| a == "--all")));
    }
    Ok(())
}

fn devices() -> R<()> {
    let list = mp_device::transport::FtdiTransport::list()?;
    if list.is_empty() {
        println!("no FTDI devices found");
    }
    for (i, d) in list.iter().enumerate() {
        let mark = if d == mp_device::transport::DESCRIPTION { "  <- MyPlasm controller" } else { "" };
        println!("{i}: {d}{mark}");
    }
    Ok(())
}

fn probe() -> R<()> {
    let t = mp_device::transport::FtdiTransport::open(mp_device::transport::DESCRIPTION)?;
    let mut d = StockDriver::new(t, MachineConfig::default());
    println!("firmware : {}", d.firmware_version()?);
    let st = d.status()?;
    println!("position : {:?} steps", st.steps);
    println!("queue    : {} entries", st.queued);
    println!("event    : {}", st.event);
    let g = d.diagnostics()?;
    println!("diag     : arc {} aux {} flags 0x{:08X}", g.arc_raw, g.aux_raw, g.flags);
    println!(
        "           params loaded {}  stopped {}  braking {}  rs485 ok {}  out1 {}  out2 {}",
        g.params_loaded(),
        g.stopped(),
        g.braking(),
        g.rs485_ok(),
        g.output(1),
        g.output(2)
    );
    let ins: Vec<String> = mp_core::config::INPUT_NAMES.iter().enumerate().map(|(i, n)| format!("{n}={}", g.input(i) as u8)).collect();
    println!("inputs   : {}", ins.join("  "));
    let s = d.link_stats();
    println!("link     : {} transactions, {} retries, {} failures", s.transactions, s.retries, s.failures);
    Ok(())
}

/// Log the RS485 plasma-interface values the controller relays in its 0xFE
/// diagnostics (arc value, second value, link / ARC OK / window bits) as CSV.
/// Loads the parameter set from the settings with the RS485 interface on, so
/// the controller polls the interface. Read-only: nothing moves. Note the
/// firmware brakes motion while RS485 is on and the interface is silent.
fn rs485log(args: &[String]) -> R<()> {
    let secs: f64 = opt(args, "--secs").map(str::parse).transpose()?.unwrap_or(30.0);
    let ms: u64 = opt(args, "--ms").map(str::parse).transpose()?.unwrap_or(100);
    let path = opt(args, "--config").map(PathBuf::from).unwrap_or_else(|| {
        crate::crash::data_dir().join("machine.toml")
    });
    let mut cfg = MachineConfig::load(&path).unwrap_or_default();
    cfg.thc.interface_enabled = true;
    let t = mp_device::transport::FtdiTransport::open(mp_device::transport::DESCRIPTION)?;
    let mut d = StockDriver::new(t, cfg);
    eprintln!("firmware {} – RS485 interface on, logging {secs} s every {ms} ms (Ctrl+C stops)", d.firmware_version()?);
    d.load_params()?;
    println!("t_s,arc_raw,aux_raw,frame_rx,link_ok,ohmic,arc_on,out1,plasma_start,flags_hex");
    let start = std::time::Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        let g = d.diagnostics()?;
        let b = |m: u32| (g.flags & m != 0) as u8;
        println!(
            "{:.2},{},{},{},{},{},{},{},{},{:08X}",
            start.elapsed().as_secs_f64(),
            g.arc_raw,
            g.aux_raw,
            b(0x200),
            b(0x400),
            b(0x800),
            b(0x1000),
            g.output(1) as u8,
            b(0x100),
            g.flags
        );
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    Ok(())
}

fn import(args: &[String]) -> R<Job> {
    let file = PathBuf::from(args.first().ok_or("missing file")?);
    let scale: f64 = opt(args, "--scale").map(str::parse).transpose()?.unwrap_or(1.0);
    let mut paths = mp_import::import_file(&file)?;
    for p in &mut paths {
        p.transform(|q| Point::new(q.x * scale, q.y * scale));
    }
    let (lo, hi) = bounds(paths.iter().flat_map(|p| p.pts.iter().copied())).ok_or("file has no geometry")?;
    let closed = paths.iter().filter(|p| p.is_closed(0.05)).count();
    let len: f64 = paths.iter().map(|p| p.length()).sum();
    println!("{}", file.display());
    println!("  paths   : {} ({} closed, {} open)", paths.len(), closed, paths.len() - closed);
    println!("  size    : {:.1} x {:.1} mm (origin {:.1}, {:.1})", hi.x - lo.x, hi.y - lo.y, lo.x, lo.y);
    println!("  cut len : {:.0} mm", len);
    let mut job = Job { paths };
    job.sequence();
    Ok(job)
}

/// Bench test on a real controller (no motors needed): one small move per
/// axis with a known period value. Logs which step counter moves and how fast,
/// to settle the axis order and the period units of command 0x1E. Outputs are
/// never touched.
///   bench [--axes 0,1,2] [--steps 400] [--period 1000] [--timeout 20]
fn bench(args: &[String]) -> R<()> {
    use std::time::{Duration, Instant};
    let axes: Vec<usize> = opt(args, "--axes").unwrap_or("0,1,2").split(',').map(str::parse).collect::<Result<_, _>>()?;
    let delta: i32 = opt(args, "--steps").map(str::parse).transpose()?.unwrap_or(400);
    let period: u16 = opt(args, "--period").map(str::parse).transpose()?.unwrap_or(1000);
    let timeout = Duration::from_secs_f64(opt(args, "--timeout").map(str::parse).transpose()?.unwrap_or(20.0));
    let csv = opt(args, "--csv").map(PathBuf::from);

    let t = mp_device::transport::FtdiTransport::open(mp_device::transport::DESCRIPTION)?;
    let mut d = StockDriver::new(t, MachineConfig::default());
    println!("firmware {}", d.firmware_version()?);
    let st = d.send(Command::Poll)?;
    println!("start    steps {:?} queue {} event {}", st.steps, st.queued, st.event);
    let r = d.send(Command::Resume)?;
    println!("resume   (0xCB) -> steps {:?} queue {} event {}", r.steps, r.queued, r.event);

    // Move to `target`, sampling the counters until they arrive or time out.
    let run_move = |d: &mut StockDriver<_>, target: [i32; 4], label: &str| -> R<()> {
        let before = d.send(Command::Poll)?;
        let ack = d.send(Command::MoveTo { steps: target, speed: period })?;
        let t0 = Instant::now();
        let mut samples: Vec<(f64, [i32; 4], u16)> = vec![(0.0, ack.steps, ack.queued)];
        let mut first_move = None;
        let mut last_change = t0;
        let mut prev = ack.steps;
        loop {
            let s = d.send(Command::Poll)?;
            let el = t0.elapsed().as_secs_f64();
            if s.steps != prev {
                if first_move.is_none() {
                    first_move = Some(el);
                }
                last_change = Instant::now();
                prev = s.steps;
            }
            samples.push((el, s.steps, s.queued));
            if s.steps == target && s.queued == 0 {
                break;
            }
            if t0.elapsed() > timeout {
                println!("  !! timeout: steps {:?} queue {} event {} (target {:?})", s.steps, s.queued, s.event, target);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Some(path) = &csv {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
            for (t, s, q) in &samples {
                writeln!(f, "{label},{period},{t:.4},{},{},{},{},{q}", s[0], s[1], s[2], s[3])?;
            }
        }
        let end = samples.last().unwrap().1;
        let moved: Vec<i32> = (0..4).map(|i| end[i] - before.steps[i]).collect();
        let dur = last_change.duration_since(t0).as_secs_f64() - first_move.unwrap_or(0.0);
        let n = moved.iter().map(|m| m.abs()).max().unwrap_or(0);
        println!(
            "  {label}: counters moved {:?} in {:.3} s (first change after {:.3} s) -> {:.0} steps/s, period {} => {:.0} period*steps/s",
            moved,
            dur,
            first_move.unwrap_or(f64::NAN),
            n as f64 / dur.max(1e-9),
            period,
            n as f64 / dur.max(1e-9) * period as f64
        );
        // Speed profile: steps/s over 4 windows (shows any acceleration ramp).
        if samples.len() > 8 && n > 0 {
            let q = samples.len() / 4;
            let prof: Vec<String> = (0..4)
                .map(|k| {
                    let (a, b) = (&samples[k * q], &samples[((k + 1) * q).min(samples.len() - 1)]);
                    let ds = (0..4).map(|i| (b.1[i] - a.1[i]).abs()).max().unwrap();
                    format!("{:.0}", ds as f64 / (b.0 - a.0).max(1e-9))
                })
                .collect();
            println!("  {label}: steps/s by quarter [{}]", prof.join(", "));
        }
        Ok(())
    };

    let home = st.steps;
    // --chain P2: queue a second move (same axis, +delta/4 further) at index P2
    // right behind the first, and print the speed every 50 ms to see how the
    // firmware changes speed between queued moves.
    if let Some(p2) = opt(args, "--chain").map(str::parse::<u16>).transpose()? {
        let ax = axes[0];
        let mut a = home;
        a[ax] += delta;
        let mut b2 = a;
        b2[ax] += delta / 4;
        d.send(Command::MoveTo { steps: a, speed: period })?;
        d.send(Command::MoveTo { steps: b2, speed: p2 })?;
        let t0 = Instant::now();
        let (mut lt, mut ls) = (0.0, home[ax]);
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let s = d.send(Command::Poll)?;
            let t = t0.elapsed().as_secs_f64();
            println!("  t {:.2}s  pos {:>7}  {:>7.0} steps/s  queue {}", t, s.steps[ax] - home[ax], (s.steps[ax] - ls) as f64 / (t - lt), s.queued);
            (lt, ls) = (t, s.steps[ax]);
            if (s.steps[ax] == b2[ax] && s.queued == 0) || t0.elapsed() > timeout {
                break;
            }
        }
        run_move(&mut d, home, "back")?;
        return Ok(());
    }
    for &ax in &axes {
        let mut tgt = home;
        tgt[ax] += delta;
        println!("axis index {ax}: +{delta} steps, period {period}");
        run_move(&mut d, tgt, "out ")?;
        run_move(&mut d, home, "back")?;
    }
    let end = d.send(Command::Poll)?;
    println!("end      steps {:?} queue {} event {}", end.steps, end.queued, end.event);
    let s = d.link_stats();
    println!("link     {} transactions, {} retries, {} failures", s.transactions, s.retries, s.failures);
    Ok(())
}

/// End-to-end test of the GUI's machine thread on a real controller (no
/// motors needed): jog + release, a step move, a job with pause/resume and a
/// job with STOP. Prints speeds (from the step counters) and states.
fn hwtest() -> R<()> {
    use crate::machine::{Cmd, Link, Machine, MachineState, RunState};
    use std::time::{Duration, Instant};
    let mut cfg = MachineConfig::default();
    cfg.allow_hw_motion = true;
    cfg.auto_connect = true;
    let m = Machine::spawn(cfg.clone(), || {});
    let wait = |what: &str, f: &dyn Fn(&MachineState) -> bool, secs: f64| -> MachineState {
        let t0 = Instant::now();
        loop {
            let s = m.state();
            if f(&s) || t0.elapsed().as_secs_f64() > secs {
                if !f(&s) {
                    println!("   !! timeout waiting for {what}");
                }
                return s;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let s = wait("connect", &|s| matches!(s.link, Link::Connected { .. } | Link::Error(_)), 5.0);
    let Link::Connected { firmware } = &s.link else { return Err(format!("not connected: {:?}", s.link).into()) };
    println!("connected, firmware {firmware}, pos {:?}", s.pos);
    // Speed sampler: mm/min along X/Y over a window.
    let speed = |secs: f64| -> f64 {
        let a = m.state().pos;
        std::thread::sleep(Duration::from_secs_f64(secs));
        let b = m.state().pos;
        ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt() / secs * 60.0
    };
    let home = m.state().pos;

    println!("1) jog X+ at {} mm/min for 1.5 s, then release", cfg.x.jog_speed);
    m.send(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: cfg.x.jog_speed });
    std::thread::sleep(Duration::from_millis(600));
    println!("   speed while held: {:.0} mm/min", speed(0.6));
    std::thread::sleep(Duration::from_millis(300));
    let at_release = m.state().pos[0];
    let t0 = Instant::now();
    m.send(Cmd::JogStop);
    let s = wait("rest", &|s| s.run == RunState::Idle, 5.0);
    println!("   stopped {:.2} mm after release, in {:.2} s; state {:?}", s.pos[0] - at_release, t0.elapsed().as_secs_f64(), s.run);

    println!("2) step move back to start X at {} mm/min", cfg.x.jog_speed);
    m.send(Cmd::MoveTo { target: [Some(home[0]), None, None], feed: cfg.x.jog_speed });
    std::thread::sleep(Duration::from_millis(400));
    println!("   speed mid-move: {:.0} mm/min", speed(0.3));
    let s = wait("idle", &|s| s.run == RunState::Idle, 10.0);
    println!("   X back at {:.3} (start {:.3})", s.pos[0], home[0]);

    // A 60 mm square, cut at 2540 mm/min, torch "on" (nothing connected).
    let p0 = m.state().pos;
    let sq = |dx: f64, dy: f64| mp_core::Point::new(p0[0] + dx, p0[1] + dy);
    let mut ops = vec![Op::PathStart { index: 0 }, Op::TorchOn { wait_arc_ok: false }, Op::Dwell { ms: 300 }];
    for (dx, dy) in [(60.0, 0.0), (60.0, 60.0), (0.0, 60.0), (0.0, 0.0)] {
        ops.push(Op::Cut { to: sq(dx, dy), feed: 2540.0, thc: false });
    }
    ops.push(Op::TorchOff);

    println!("3) square job at 2540 mm/min: pause after 1.2 s, resume, finish");
    let t0 = Instant::now();
    m.send(Cmd::Run { ops: ops.clone(), start_at: 0, work_z: 0.0, label: "Test".into() });
    std::thread::sleep(Duration::from_millis(700));
    println!("   cutting speed: {:.0} mm/min", speed(0.4));
    m.send(Cmd::Pause);
    let s = wait("paused", &|s| s.log.back().is_some_and(|l| l.contains("Paused at")), 5.0);
    println!("   {}  pos ({:.2}, {:.2})", s.log.back().unwrap(), s.pos[0] - p0[0], s.pos[1] - p0[1]);
    let before = m.state().pos;
    std::thread::sleep(Duration::from_millis(500));
    let after = m.state().pos;
    println!("   moved while paused: {:.3} mm", ((after[0] - before[0]).powi(2) + (after[1] - before[1]).powi(2)).sqrt());
    m.send(Cmd::Resume);
    let s = wait("finish", &|s| s.run == RunState::Idle, 30.0);
    println!("   finished in {:.1} s at ({:.3}, {:.3}) rel. start; {}", t0.elapsed().as_secs_f64(), s.pos[0] - p0[0], s.pos[1] - p0[1], s.log.back().unwrap());

    println!("4) same job, STOP after 1 s");
    m.send(Cmd::Run { ops, start_at: 0, work_z: 0.0, label: "Test".into() });
    wait("running", &|s| s.run == RunState::Running, 5.0);
    std::thread::sleep(Duration::from_millis(1000));
    let t0 = Instant::now();
    m.send(Cmd::Stop);
    wait("idle", &|s| s.run == RunState::Idle, 5.0);
    let t_idle = t0.elapsed().as_secs_f64();
    // Time until the step counters stop changing.
    let mut last = m.state().pos;
    let mut t_rest = 0.0;
    let mut still = 0;
    while t0.elapsed().as_secs_f64() < 3.0 {
        std::thread::sleep(Duration::from_millis(20));
        let p = m.state().pos;
        if p == last {
            still += 1;
            if still == 5 && t_rest == 0.0 {
                t_rest = t0.elapsed().as_secs_f64() - 0.1;
            }
        } else {
            still = 0;
            t_rest = 0.0;
        }
        last = p;
    }
    println!("   state Idle after {:.2} s, motion at rest after {:.2} s, queue {}", t_idle, t_rest, m.state().queue);
    println!("5) go back to start right after a STOP (held until braking ends)");
    m.send(Cmd::Run { ops: vec![Op::Cut { to: sq(30.0, 0.0), feed: 2540.0, thc: false }], start_at: 0, work_z: 0.0, label: "Test".into() });
    std::thread::sleep(Duration::from_millis(500));
    m.send(Cmd::Stop);
    m.send(Cmd::MoveTo { target: [Some(home[0]), Some(home[1]), None], feed: 2540.0 });
    std::thread::sleep(Duration::from_millis(300));
    let s = wait("idle", &|s| s.run == RunState::Idle && s.queue == 0, 15.0);
    std::thread::sleep(Duration::from_millis(1500));
    let s2 = m.state();
    let _ = s;
    println!("   returned to start: ({:.3}, {:.3}) vs ({:.3}, {:.3})", s2.pos[0], s2.pos[1], home[0], home[1]);
    for l in m.state().log.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
        println!("   log {l}");
    }
    Ok(())
}

/// The GUI's jog path on the real controller: hold X+ for `--ms`, release,
/// return to the start. Prints speed and stop distance.
fn jogtest(args: &[String]) -> R<()> {
    use crate::machine::{Cmd, Link, Machine, RunState};
    use std::time::{Duration, Instant};
    let ms: u64 = opt(args, "--ms").map(str::parse).transpose()?.unwrap_or(500).min(1500);
    let mut cfg = match opt(args, "--config") {
        Some(p) => MachineConfig::load(p.as_ref())?,
        None => MachineConfig::default(),
    };
    cfg.allow_hw_motion = true;
    cfg.auto_connect = true;
    let m = Machine::spawn(cfg.clone(), || {});
    let t0 = Instant::now();
    while !matches!(m.state().link, Link::Connected { .. }) {
        if t0.elapsed() > Duration::from_secs(5) {
            return Err(format!("not connected: {:?}", m.state().link).into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    let home = m.state().pos;
    println!("start X {:.3}", home[0]);
    m.send(Cmd::JogStart { dir: [1.0, 0.0, 0.0], feed: cfg.x.jog_speed });
    let t0 = Instant::now();
    let mut last = (0.0, home[0]);
    while t0.elapsed() < Duration::from_millis(ms) {
        std::thread::sleep(Duration::from_millis(100));
        let s = m.state();
        let t = t0.elapsed().as_secs_f64();
        let fl = s.diag.map(|g| g.flags).unwrap_or(0);
        println!("  {:>5.0} ms  X {:>8.3}  {:>6.0} mm/min  queue {:>3}  flags 0x{fl:08X}", t * 1e3, s.pos[0], (s.pos[0] - last.1) / (t - last.0) * 60.0, s.queue);
        last = (t, s.pos[0]);
    }
    let at = m.state().pos[0];
    m.send(Cmd::JogStop);
    let t1 = Instant::now();
    while m.state().run != RunState::Idle && t1.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let s = m.state();
    println!("released at X {:.3}; at rest {:.3} ({:.2} mm later, {:.2} s)", at, s.pos[0], s.pos[0] - at, t1.elapsed().as_secs_f64());
    m.send(Cmd::MoveTo { target: [Some(home[0]), None, None], feed: cfg.x.jog_speed });
    std::thread::sleep(Duration::from_millis(300));
    let t2 = Instant::now();
    while m.state().run != RunState::Idle && t2.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("back at X {:.3}", m.state().pos[0]);
    for l in m.state().log.iter() {
        println!("  log {l}");
    }
    Ok(())
}

/// Small instrumented move: X +mm and back at jog speed, printing step
/// counters, queue and controller flags every ~10 ms.
fn movetest(args: &[String]) -> R<()> {
    use std::time::{Duration, Instant};
    let mm: f64 = opt(args, "--mm").map(str::parse).transpose()?.unwrap_or(3.0_f64).clamp(-20.0, 20.0);
    let feed: f64 = opt(args, "--feed").map(str::parse).transpose()?.unwrap_or(2540.0);
    let t = mp_device::transport::FtdiTransport::open(mp_device::transport::DESCRIPTION)?;
    let cfg = match opt(args, "--config") {
        Some(p) => MachineConfig::load(p.as_ref())?,
        None => MachineConfig::default(),
    };
    let mut d = StockDriver::new(t, cfg);
    if args.iter().any(|a| a == "--params") {
        d.load_params()?;
        println!("loaded parameter set");
    }
    let (p, _) = d.position_mm()?;
    d.set_tracked_position(p);
    for (label, to) in [("out ", [p[0] + mm, p[1], p[2]]), ("back", p)] {
        let g = d.diagnostics()?;
        println!("{label}: from {:.3} to {:.3}, flags before 0x{:08X}", d.tracked_position()[0], to[0], g.flags);
        let t0 = Instant::now();
        let from = d.tracked_position();
        d.move_planned(to, feed)?;
        let _ = from;
        let mut last = i32::MIN;
        let mut still = 0;
        while t0.elapsed() < Duration::from_secs(6) && still < 30 {
            let s = d.status()?;
            let g = d.diagnostics()?;
            if s.steps[0] != last || still == 0 {
                println!("  {:>6.0} ms  x {:>7}  queue {:>3}  flags 0x{:08X}", t0.elapsed().as_secs_f64() * 1e3, s.steps[0], s.queued, g.flags);
            }
            still = if s.steps[0] == last && s.queued == 0 { still + 1 } else { 0 };
            last = s.steps[0];
            std::thread::sleep(Duration::from_millis(10));
        }
        let (q, _) = d.position_mm()?;
        println!("  ended at {:.3} mm (target {:.3})", q[0], to[0]);
        d.set_tracked_position(q);
    }
    Ok(())
}

/// Timing of a controlled stop (0xC8) and when the controller accepts new
/// moves again.
fn stoptest() -> R<()> {
    use std::time::{Duration, Instant};
    let t = mp_device::transport::FtdiTransport::open(mp_device::transport::DESCRIPTION)?;
    let mut d = StockDriver::new(t, MachineConfig::default());
    let (p, _) = d.position_mm()?;
    d.set_tracked_position(p);
    d.jog_start([p[0] + 500.0, p[1], p[2]], 2540.0)?;
    std::thread::sleep(Duration::from_millis(800));
    let t0 = Instant::now();
    let st0 = d.link.stats;
    d.halt()?;
    let st1 = d.link.stats;
    println!("halt() took {:.1} ms, retries during it: {}", t0.elapsed().as_secs_f64() * 1e3, st1.retries - st0.retries);
    let mut last = d.status()?.steps;
    let mut still = 0;
    while still < 3 {
        std::thread::sleep(Duration::from_millis(10));
        let s = d.status()?;
        still = if s.steps == last { still + 1 } else { 0 };
        last = s.steps;
    }
    println!("at rest after {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
    for delay in [0u64, 300, 1000] {
        std::thread::sleep(Duration::from_millis(delay));
        let (p, _) = d.position_mm()?;
        d.set_tracked_position(p);
        d.move_planned([p[0] - 5.0, p[1], p[2]], 2540.0)?;
        std::thread::sleep(Duration::from_millis(600));
        let (q, s) = d.position_mm()?;
        println!("move 5 mm after +{delay} ms: moved {:.2} mm, queue {}", p[0] - q[0], s.queued);
    }
    // Stop sent while braking: does a Resume during braking get undone?
    let (p, _) = d.position_mm()?;
    d.set_tracked_position(p);
    d.jog_start([p[0] - 500.0, p[1], p[2]], 2540.0)?;
    std::thread::sleep(Duration::from_millis(800));
    d.smooth_stop()?;
    std::thread::sleep(Duration::from_millis(50));
    let (p, _) = d.position_mm()?;
    d.set_tracked_position(p);
    d.move_planned([p[0] + 3.0, p[1], p[2]], 2540.0)?;
    std::thread::sleep(Duration::from_millis(1500));
    let (q, s) = d.position_mm()?;
    println!("move sent 50 ms into braking: ended {:.2} mm from its target, queue {}", (p[0] + 3.0 - q[0]).abs(), s.queued);
    Ok(())
}

fn simulate(args: &[String]) -> R<()> {
    let job = import(args)?;
    let cfg = match opt(args, "--config") {
        Some(p) => MachineConfig::load(p.as_ref())?,
        None => MachineConfig::default(),
    };
    let params = match opt(args, "--params") {
        Some(p) => legacy::read_par_file(p.as_ref())?,
        None => CutParams::default(),
    };
    println!("  params  : {} – {} mm/min, pierce {} ms", params.name, params.cut_speed, params.pierce_time_ms);
    let ops = job.to_ops(&cfg, &params);
    let pierces = ops.iter().filter(|o| matches!(o, Op::TorchOn { .. })).count();

    let mut sim = SimController::new();
    sim.drop_every = Some(50); // exercise the retry path a little
    let mut d = StockDriver::new(sim, cfg);
    let mut sent = 0;
    d.run(&ops, &mut |i| {
        sent = i + 1;
        true
    })?;
    let s = d.link_stats();
    let sim = d.link.transport_mut();
    sim.run_queue();
    let executed = sim.log.iter().filter(|r| Command::Raw(**r).is_queued()).count();
    println!("  ops     : {} ({} pierces), all {} sent", ops.len(), pierces, sent);
    println!("  device  : {} queued commands executed, final steps {:?}", executed, sim.steps);
    println!("  link    : {} transactions, {} retries (1 in 50 replies dropped on purpose), {} failures",
        s.transactions, s.retries, s.failures);
    Ok(())
}
