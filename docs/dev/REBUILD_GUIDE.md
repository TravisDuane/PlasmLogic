# PlasmLogic: what we built, and how to build it again from scratch

This guide is for rebuilding PlasmLogic from nothing, or handing it to someone else. It
covers:

* the decisions and why;
* the toolchain and its traps;
* the crate layout;
* the build order, phase by phase, with what each piece must do and how it is
  tested;
* a full feature checklist;
* the history of fixes from the machine runs.

The controller side (FTDI, frames, commands, flags, speed table, RS485) is in
[../PROTOCOL.md](../PROTOCOL.md). Read that first; this guide
refers to it as "the protocol doc".

---

## 1. Goal and ground rules

* **Replace the MyPlasm CNC PC program** (Delphi, Windows) for a plasma table
  driven by the **stock MyPlasm controller** (STM32F103 + FTDI USB).
  * Keep the stock firmware: no flashing, so the original program still works.
* **Rust + egui** (eframe), Windows, one exe, no installer.
* The GUI never waits on USB. A **worker thread** owns the controller and
  publishes a state snapshot about 30 times a second.
* **Offline simulation is a first-class mode.** Every feature must work and be
  testable with no controller (`PLASMLOGIC_OFFLINE=1`).
* **Plan motion on the PC.** The firmware only does straight moves at a
  "speed index" and never slows down by itself. Ramps, corners and stops are
  planned on the host.
* **Don't move the real machine in tests.** Hardware checks are explicit CLI
  commands. Motion on the real controller can be locked in Settings → Software.
* How this machine is used, and so what the defaults should be:
  * parts are snapped to the torch or laser point, not to a work origin (W0);
  * mostly Z is homed;
  * backlash is only tested, not compensated;
  * no rotary A axis (A is the second Y motor);
  * an air solenoid on an output.

---

## 2. Toolchain (Windows)

* Rust via rustup, **stable-x86_64-pc-windows-gnu** (no MSVC / Visual Studio
  needed).
* PATH: `$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"`.
* Commands:

  ```powershell
  cargo build                         # day-to-day (optimised dev profile)
  cargo test --workspace
  cargo build --release -p mp-app     # the exe for the laptop
  ```

### 2.1 Traps and their fixes

* **`windows-link` patch** (`patches/windows-link`, wired up in the root
  `[patch.crates-io]`).
  * With the GNU linker, `raw-dylib` imports plus mingw import libraries for
    the same DLLs left import slots unbound. The exe crashed before `main`.
  * The patch links those functions through `windows_x86_64_gnu`'s import
    library.
* **`webbrowser` patch** (`patches/webbrowser`). eframe pulls it in, and its
  `raw-dylib` import of shlwapi needs `dlltool`, which isn't there. The patch
  routes it through windows-link.
* **Dev profile**:
  * `opt-level = 1`, dependencies at 3 (the unoptimised GUI and planner were
    laggy).
  * `debug = "line-tables-only"`: full debug info made a 430 MB exe that took
    seconds to load from the hard disk.
* **No extra crates for Windows APIs.** FTDI D2XX (`ftd2xx.dll`), COM ports
  (kernel32), XInput and winmm joysticks are all bound by hand with
  `LoadLibraryW` / `GetProcAddress` / `extern "system"`. This avoids the
  dlltool step and lets the app run without those DLLs.
* **Locked exe**: a running `plasmlogic.exe` locks `target\debug\plasmlogic.exe`
  and the build fails.
  * Rename the running file (`plasmlogic.oldN.exe`); Windows allows renaming a
    running exe.
  * Stop processes by PID only, never by name.
* **PowerShell editing**: `machine.rs` is LF. Mixed CRLF lines break
  exact-match replacements, so normalise line endings before scripted edits.
* Don't name a PowerShell helper function `R`, `rm` and so on: built-in
  aliases win (`R` = `Invoke-History`).

### 2.2 Dependencies

| Crate | Uses |
|---|---|
| mp-core | `serde`, `toml`, `thiserror`, `cavalier_contours` 0.9 (kerf offsets) |
| mp-import | `mp-core`, `thiserror` |
| mp-device | `mp-core`, `thiserror`, `log` |
| mp-app | all of the above, `eframe` 0.38, `rfd` 0.18 (file dialogs), `serde`, `toml` |

---

## 3. Layout

```
plasmlogic/
  Cargo.toml                 workspace, patches, profiles
  crates/
    mp-core/                 no I/O to hardware; pure logic + config
      geom.rs                Point, Polyline (layer, colour, kind: Cut/Mark/Peck), arc flattening, area, bounds
      config.rs              MachineConfig (TOML), CutParams (material presets), all enums and defaults
      legacy.rs              readers for MyPlasm store\par_* and advanced.txt
      cam.rs                 "MyMiniCam": part/hole roles, direction, pierce points, leads, kerf offset, small holes, order
      toolpath.rs            Job → Vec<Op> (the job program), macros, park, air, scribe, fire sequence
    mp-import/               dxf.rs, hpgl.rs (.plt), gcode.rs (.tap), minicad.rs (.2d) → Vec<Polyline>
    mp-device/
      transport.rs           Transport trait + FtdiTransport (D2XX loaded at run time)
      frame.rs               24-byte frame, checksum, Link (sequence numbers, retries, stats)
      command.rs             typed Command → Request, Status, Diag (flags), cfg bits, queue sizes
      speed_table.rs         381-entry firmware table, steps_per_s, index_for
      plan.rs                motion planner (corners, accel stairs, decel segments, 30k-step split), Kin
      driver.rs              MachineDriver trait + StockDriver (compile ops → commands, halt, torch, params)
      sim.rs                 SimController: an in-process fake controller for tests
      serial.rs              plain Win32 COM port (for the I/O expander)
    mp-app/                  the exe `plasmlogic`
      main.rs                CLI if args look like a subcommand, else GUI
      cli.rs                 devices, probe, bench, hwtest, stoptest, movetest, jogtest, rs485log, import, simulate, config
      machine.rs             worker thread: connect, poll, jobs (chunks), jog, pause/resume, arc loss/restart, inputs, sim
      homing.rs              host-driven homing and the material probe (phase machine)
      thc.rs                 THC control loop + simulated plate / arc-voltage model
      expander.rs            I/O expander link (text protocol, simulated board)
      gui/
        mod.rs               App: state, side panels, job building, save_cfg, fixed_column helper
        panels.rs            status bar, Position/Jog/IO/Torch height/Program/Material/Job/Cut path/Layers cards
        canvas.rs            the sheet view: bed, parts, paths, rapids, torch, snapping, right-click menu
        settings.rs          Settings window (tabs: Machine, Electronics, Functions, I/O & macros, Expander, Gamepad, Software)
        thc_chart.rs         THC readout + 12 s chart in the Torch height card
        gamepad.rs           XInput + winmm joystick, button mapping, jog from sticks
        select.rs            multi-select, clipboard, undo/redo of part edits
        expander_ui.rs       expander settings / I/O card part
        alerts.rs            E-STOP overlay and other modal warnings
        theme.rs             colours, cards, lamps, four themes
  firmware/expander/         expander.ino + README (Arduino / ESP32)
  patches/                   windows-link, webbrowser (see 2.1)
  docs/                      this guide, ../PROTOCOL.md
  dist/PlasmLogic/           laptop package (exe, settings, Install settings.cmd, README.txt, expander-firmware)
```

**Rule:** put a feature in the lowest crate that can own it.

* A file format goes in `mp-import`.
* A process step goes in `mp-core::toolpath` as an `Op`.
* A controller type is a new `MachineDriver` in `mp-device`.
* Screens go in `mp-app/gui`.

---

## 4. Build order (phases)

Each phase is usable and tested before the next. The **tests to write** are
the ones that caught real bugs.

### Phase 1: core types and config (mp-core)

1. `geom`:
   * `Point`, `Polyline { pts, layer, colour, kind }`;
   * `flatten_arc` (fixed chord tolerance), signed area, bounds, closed check
     (0.05 mm).
2. `config`:
   * `MachineConfig` with `#[serde(default)]` on every struct, so old files
     still load when fields are added;
   * saved as TOML in `%APPDATA%\PlasmLogic\machine.toml`;
   * material presets (`CutParams`) as one TOML each in `materials\`.
   * Sections (defaults in brackets):
     * **Axes x/y/z (a optional)**: `mm_per_rev` (38.1; Z 6.35), `steps_per_rev`
       (3200; Z 800), `max_speed` (10 160; Z 2 540 mm/min), `accel` (500;
       Z 300 mm/s²), `jog_speed` ("Hand speed", 2 540; Z 1 016), `safe_speed`,
       `soft_min` / `soft_max`, `invert_dir`, `homing_speed`, `backlash`
       (shown only), `accel_ramp` (MyPlasm units, kept but unused).
       `steps_per_mm = steps_per_rev / mm_per_rev`.
     * **thc**: `interface_enabled`, `plasma_start_rs485` (fire over RS485),
       `wait_arc_ok`, `voltage_divider`, `voltage_calibration_pct`, voltage
       window, THC `speed`, `anti_dive_pct`, `high_speed`, `enabled`,
       `target_volts`.
       * ARC auto restart: `arc_auto_restart`, `restart_backup_mm` (3),
         `restart_delay_ms` (500), `restart_pierce_ms` (0),
         `restart_max_per_path` (2), `restart_max_per_job` (5),
         `restart_skip_end_mm` (2), `start_retries` (1).
     * **sensing**: `ohmic`, `floating_switch`, corrections, detection height /
       speed, `transfer_height_max` (0 = off).
     * **io**: `inputs_nc[8]`; `out1`/`out2` mode (Plasma on/off, Scriber /
       marker, On during work, Air solenoid…); `in1`/`in2` mode (Start, Pause,
       Start/pause, STOP, Plasma/Scribe while held, macro, ARC OK);
       `use_estop`, `use_collision`, `home_limits`, `arc_loss_pause`,
       `air_off_delay_s`, `air_pre_ms`.
     * **homing**: `corner`, `z_up`, `backoff` (3 mm), `slow_pct`, `dual_y`,
       `y2_input` (6 = Input 1), `y2_reverse`. Also `home_switches`,
       `homing_sequence`.
     * **functions**: laser / scriber offsets, `scriber_height`,
       `scriber_travel_height` (0 = normal travel height),
       `next_sense_distance`, delay before start, backlash test distance…
     * **gamepad**, **expander**, `park[6]` (F1–F4 + start / finish),
       `park_at_start/finish`.
     * Machine-wide: `kerf` (1.5), `corner_full_speed_deg` (30),
       `corner_slowdown` (2), `speed2_below_size`, `auto_connect`,
       `allow_hw_motion`, `safe_speed_until_homed`, `theme`,
       `imperial_display`.
     * Macros: `macros` (named step lists), `before_fire`, `after_cut`,
       `job_end`, `scribe_before`, `scribe_after`, `scribe_end`. Steps: Z up
       by / Z to / Z top / wait / output / move XY by / go to table XY /
       expander out / wait for expander input.
   * `CutParams`: cut speed, speed 2, cut / pierce / travel height, pierce ms,
     leads (Off / Line / Arc + length), `auto_direction`, `kerf_comp`,
     `mark_speed`, small holes (size, mode Cut / Scribe / Peck, round only).
   * **Migration pattern**: fields that moved to the machine config (kerf, THC
     on, THC volts) are read from old presets as `old_*`
     (`skip_serializing`). On first start the app copies them over once (when
     `machine.toml` has no `kerf` key).
3. `legacy`:
   * `store\par_<name>` = 7 lines: speed, speed 2, cut height, THC V, pierce
     height, pierce ms, travel height;
   * `advanced.txt` = `key=value` with `//` comments.

### Phase 2: import (mp-import)

* **DXF**: LINE, ARC, CIRCLE, ELLIPSE, LWPOLYLINE (with bulges),
  POLYLINE/VERTEX, SPLINE. Keep each path's layer and colour.
* **HPGL (.plt)**: IN, SP, PU, PD, PA, PR, LT, CI; 40 plotter units = 1 mm. Pen = layer; pens other than 1 come in as marking paths (MyPlasm "Grav/Scriber").
* **G-code (.tap)**:
  * G0/G1/G2/G3 (I/J), G20/G21, G90/G91;
  * split paths on rapids and on M3/M5-style torch on/off;
  * ignore Z (heights come from the material).
* **MyMiniCAD (.2d)**: XML `<vertex>` / `<edge>`.
* Test: every file in `MyPlasmCNC\example` imports (`tests/examples.rs`).

### Phase 3: the controller link (mp-device)

Follow the protocol doc.

1. `Transport` trait (`write_all`, `read_exact(timeout)`, `purge`), and
   `FtdiTransport`:
   * open by description, 921 600 8N2, latency 2 ms, timeouts 5 / 100;
   * tell "busy" (listed but can't open) apart from "not found".
2. `frame`: `Request`/`Reply` encode / decode, checksum `0x55 + Σ`, `Link`
   with sequence numbers and 16 retries.
   * Tests: the checksum matches the host's algorithm; round trip; a
     corrupted reply is rejected.
3. `command`:
   * the typed commands, and `is_queued()` (`0x01–0x18`, `0x1E`, `0x1F`,
     `100`);
   * `Diag` flag getters (input, outputs, rs485_ok, arc_on_rs485,
     plasma_start, braking, stopped, params_loaded).
4. `speed_table`: the 381 values, `steps_per_s`, `index_for` (never faster
   than asked). Test against the bench numbers (50 → 296, 100 → 797,
   200 → 5771, 250 → 15516 steps/s).
5. `sim::SimController`, a fake controller over the same frames:
   * a queue that runs N commands per frame;
   * counters, outputs;
   * `0xC8` clears the queue and stops; `0xCB` resumes;
   * a log of received requests for assertions;
   * an optional dropped-reply rate to exercise retries.
6. `plan` (see the protocol doc, section 7.1).
   * `Kin`: steps per mm, accel, corner settings, origin, per-motor sign
     (reverse), A slaved to Y.
   * Tests:
     * a fast move brakes to a stop;
     * short moves never exceed what can be stopped;
     * straight joins keep speed, corners slow;
     * arcs keep the cut speed;
     * 30° bends don't brake;
     * rapids ramp at the set acceleration (peak < 1.4×);
     * short rapids with the accel limit still stop;
     * distances and feeds are right (100 mm X = 8399 steps; cruise within
       2 %);
     * many tiny segments run smoothly;
     * long moves split on the line.
7. `driver::StockDriver`:
   * `compile(ops)` → commands: rapids at each moving axis's max speed;
     Plasma Interface torch as `0xCF/0xD0`, otherwise `0x11/0x12` (+ `0x18`
     wait for ARC OK);
   * `move_planned`, `jog_start` / `jog_segment` / `jog_piece`, `smooth_stop`;
   * `halt` (torch off → OUT1 off → marker off → `0xC8`);
   * `set_torch_now` (torch ≠ OUT1 pin);
   * `load_params` (`0xCD` + `0xCA`), `diagnostics`.

### Phase 4: the job program (mp-core: cam + toolpath)

1. `cam`:
   * role by nesting (even depth = part outline, odd = hole, open = no side);
   * direction (outlines clockwise, holes counter-clockwise);
   * pierce point: picked, or the point nearest the torch, off corners;
   * leads on the scrap side (shrunk to fit small holes);
   * per-contour overrides (flip lead side, pierce point);
   * **kerf**: offset half the kerf into the scrap with cavalier_contours.
     A contour too small stays on the line and shows red; holes narrower than
     2× kerf are flagged amber;
   * **small holes**: cut / scribe (a + and the circle) / peck (one pierce),
     true circles only by default;
   * **order**: marks first, then innermost contours first, nearest neighbour
     within each level.
2. `toolpath::Job::to_ops(machine, params)` builds the job program:
   * air on (+ pre-flow wait), "during work" outputs on, park at start;
   * for each path:
     * `PathStart`;
     * Z to travel height (scribe travel height for marks);
     * marks: rapid to point − scriber offset → Z scriber height → "before
       scribe" macro → marker on → cuts at mark speed → marker off → "after
       scribe" → (last mark) "scribe end";
     * cuts / pecks: rapid → probe (unless within next-sense distance) →
       **fire**: Z to fire height (transfer height if the pierce height is
       above it), "before fire" macro, `TorchOn`, Z up to the pierce height if
       it fired lower → pierce dwell → Z cut height → cuts (speed 2 for small
       parts; THC flag if THC is on and the interface is enabled) → `TorchOff`
       → "after cut" macro;
   * then travel height, outputs off, park at finish, "job end" macro.
   * Tests: marking uses the marker output, offset and speed; scribe macros
     wrap each mark; marks travel at the scribe travel height; fires at the
     transfer height then rises to the pierce height; park and finish macro
     order.

### Phase 5: the worker thread (mp-app/machine.rs)

The loop:

* drain GUI commands (`Cmd`);
* auto-connect every 3 s when idle;
* `tick_hw()` or `tick_sim(dt)`, then air and expander ticks;
* publish the state (at most ~30 Hz while busy);
* sleep 8 ms busy / 40 ms idle.

What it covers:

* **Connect**: open → version → `load_params`. Homing is lost on reconnect.
* **Polling**: counters every tick; `0xFE` every tick while homing, probing
  or braking, 30 Hz moving, 10 Hz idle.
* **Jobs on the controller** (`HwJob`):
  * chunks split at host ops (Dwell, ProbeMaterial, ExpOutput, ExpWait);
  * streaming under a 20 ms budget per tick and the queue high-water mark;
  * immediate commands held until the machine is still;
  * wait for ARC OK with retries;
  * pause / resume via `pick_resume_cmd` + `resume_ops` (re-pierce, re-enable
    outputs);
  * arc-loss detection → pause or **ARC auto restart** (`plan_restart`: back
    up along the cut, re-fire in the kerf, cut forward; limits; skip near the
    end);
  * material probe between chunks (shifts later Z);
  * finish.
* **Jog**: streamed pieces, accel-limited start, deferred commands while
  braking, direction-change handling, jog watch (a still axis's counter must
  not change).
* **Go to**: `move_planned`, then an arrival check in the log.
* **Inputs**: E-STOP latch (Unlock needed), collision, home switches as
  limits (not while homing), general inputs → actions, the dual-Y switch input
  excluded from general use.
* **Outputs**: `TORCH` (0) vs pins 1 / 2; air solenoid with off delay;
  "during work".
* **Simulator** (`tick_sim`): moves at feed with acceleration, Z, THC model,
  uneven plate, simulated inputs, arc loss button.
* Tests:
  * sim THC follows the plate and holds in corners;
  * expander lights, interlock and macro steps;
  * restart planning backs up in the kerf and skips near the end;
  * host waits split the fire sequence (no `0xCF` before a wait has ended);
  * sim arc auto restart and its limit;
  * the limit switch stops a job;
  * 0 V means the arc is out.

### Phase 6: homing and probing (mp-app/homing.rs)

Phase machine: `Say`, `Settle`, `Clear`, `Seek`, `Move`, `Arrive`,
`SetOrigin`. See the protocol doc, section 7.4.

* Tests (against the simulator with fake switches):
  * homes a corner and squares a dual Y (with mirrored Y2 and reversed X);
  * backs off a switch that starts closed;
  * backs off a sticky switch until it opens;
  * no `0xC8` sent;
  * the probe finds the plate.

### Phase 7: GUI (mp-app/gui)

* **Layout**:
  * top bar (Open, Settings, Log, connection, STOP);
  * left panel 320 px: Position, Jog, I/O, Torch height (+ THC);
  * right panel 340 px: Program, Material, Job / Cut path / Layers tabs;
  * canvas in the middle; status bar at the bottom.
* **Side panels must not be overlapped by the canvas.** egui side panels grow
  to fit content wider than their size, and the CentralPanel then draws over
  them. Fix (`fixed_column` in gui/mod.rs):
  * a vertical `ScrollArea` with `auto_shrink([false, false])`;
  * `set_max_width(available − scrollbar)`;
  * a clip rect at that width;
  * wide rows use `horizontal_wrapped`, and grids use small fixed widths.
  * This came up many times. Check it whenever a card gets a new row.
* **Canvas**:
  * bed = soft limits; parts drawn with roles and leads; dashed rapids;
  * torch, laser and scribe markers; the cut-so-far in orange;
  * drag to place with snapping to the torch / laser; the 3×3 reference grid;
  * right-click menu: Move torch / laser / scribe here, Set work origin, Start
    from nearest path, Pierce here, Flip lead side, Cut this part first,
    Remove;
  * **no W0 marker** (removed, not wanted).
* **Status bar**: USB state, retries / queue, Torch, Out 1 (with RS485), Out 2,
  **ARC xx V** (always visible), Homed, gamepad, run state, feed, last log
  line.
* **Torch height card**: side view **not to scale**: plate, cut, pierce and
  travel lines evenly spaced (`height_knots` / `knot_frac`), the torch tip
  placed between them; the arc animation; buttons Z0 = plate here / To travel
  / To pierce / Z top; THC tick and target V; the 12 s THC chart in the sim.
* **Settings window** tabs: Machine, Electronics, Functions, I/O & macros,
  Expander, Gamepad, Software. Every field has hover help. Amber marks fields
  that only partly work.
* Keys: arrows / PgUp / PgDn jog, Space pause / resume, Esc STOP, Delete,
  Ctrl+C/X/V/D/Z/Y/A, Ctrl+arrows nudge, F fit, Ctrl+O.
* Themes: High contrast (default), Orange & grey, Workshop light, Steel blue.
* Environment switches:
  * `PLASMLOGIC_OFFLINE=1` stays in simulation;
  * `PLASMLOGIC_AUTORUN=1` starts the loaded job (simulation only);
  * `PLASMLOGIC_OPEN_SETTINGS=<tab>` opens the settings at that tab;
  * `PLASMLOGIC_DEMO_ESTOP=1` starts with the E-STOP lock shown;
  * `PLASMLOGIC_TRACE=1` logs every command to stderr.

### Phase 8: extras

* **Gamepad**:
  * XInput (xinput*.dll) and any winmm joystick (32 buttons + hat);
  * sticks jog (Z on the right stick or a chosen axis);
  * a button table with "Listen";
  * actions: start, STOP, pause, plasma, outputs, jog, speed ±, home, zero,
    unlock, macros.
* **I/O expander**: `firmware/expander/expander.ino` + `expander.rs`. The
  protocol is in the protocol doc, section 10.
  * Outputs follow the machine state or are switched by hand / macros.
  * Inputs: Required to cut, general actions, Wait-for-input steps.
* **Backlash test**: an axis goes back and forth by a distance until STOP.
* **Park positions** F1–F4, park at start / finish.
* **Trace outline** with the chosen head point.

### Phase 9: package for the shop laptop

1. `cargo build --release -p mp-app`.
2. `dist/PlasmLogic/`:
   * `PlasmLogic.exe` (the release exe renamed);
   * `settings\` (machine.toml + materials);
   * `Install settings.cmd` (copies settings to `%APPDATA%\PlasmLogic` **only
     if the laptop has none**);
   * `README.txt`;
   * `expander-firmware\`.
3. Zip it to `dist/PlasmLogic.zip`.
   * If the dist exe is running it is locked: zip from a staging copy.
4. The laptop needs Windows 10/11 64-bit and the FTDI driver (already there if
   MyPlasm works). Updating = replace the exe only; settings stay in
   `%APPDATA%`.

---

## 5. Feature checklist (everything built so far)

**Files and parts**

- [x] DXF / PLT / TAP / 2D import, several files = several parts of one job
- [x] Parts list in cut order: reorder, remove, add, clear; drag to place; stays inside the soft limits
- [x] Snap a part's corner / edge / centre to the torch or laser; 3×3 reference grid
- [x] Multi-select, copy / cut / paste / duplicate, nudge, undo / redo
- [x] Layers: Plasma / Marker / Off per DXF layer or PLT pen
- [x] "Move inside" when the job runs outside the work area

**Cut path**

- [x] Part / hole roles, direction, leads (Off / Line / Arc), pierce point picking, flip lead side
- [x] Kerf offset (machine setting), too-small contours flagged
- [x] Small holes: cut / scribe / peck, round only
- [x] Order: marks, holes before outlines, nearest neighbour
- [x] Speed 2 for small parts

**Process**

- [x] Fire sequence: transfer height → before-fire macro → torch → rise to pierce height → pierce delay → cut height
- [x] Macros (named + before fire / after cut / job end / scribe before / after / end)
- [x] Scriber / marker with offset, height and **its own travel height**
- [x] Air solenoid with pre-flow and post-flow delay
- [x] Park positions and park at start / finish
- [x] Material probing (ohmic / floating head) with next-sense distance
- [x] THC: simulated loop with anti-dive and voltage window; target volts and THC on/off in the machine settings. The firmware THC is kept off; real THC on the controller is **not done yet**.

**Controller**

- [x] FTDI D2XX link, retries, link stats, busy / not-found, auto-connect
- [x] Parameter set + arc scale on connect
- [x] Planned motion with acceleration limit, corner slowdown, exact stops
- [x] Streamed jobs with host-timed waits and host ops
- [x] Jog (continuous + step), accel-limited start, safe speed until homed
- [x] Go to / Move torch here, with an arrival check in the log
- [x] Pause / resume (re-pierce), STOP, E-STOP latch + Unlock, collision
- [x] Home switches as limits; host homing with back-off until open; dual Y squaring; no `0xC8` at the switch
- [x] Torch via Plasma Interface (`0xCF/0xD0`) or OUT1; torch button turns off; OUT1 its own output
- [x] Wait for ARC OK with start retries
- [x] Arc-out detection: ARC OK flag, ARC OK input, or arc voltage < 15 V
- [x] ARC auto restart (back up, re-fire in the kerf, limits, skip near the end); pause no longer hangs on a stuck braking flag
- [x] Motor reverse per axis (A follows Y, optional mirror)
- [x] Material detect guard: Z-down jog / go-to stops when it closes; no lower while closed
- [x] Torch on by hand switches off when the arc goes out; the on-screen flame follows the arc

**Screen**

- [x] Fixed-width side panels that scroll, never covered
- [x] Torch height card (not to scale) + THC chart
- [x] Rotate / mirror parts; run-on before torch off; THC on the controller (host loop)
- [x] Arc voltage always in the status bar
- [x] I/O card: live inputs, outputs with buttons, RS485 / arc / plasma start / ohmic lamps
- [x] Log window, toasts, E-STOP overlay, themes, hover help everywhere

**Extras**

- [x] Gamepad (XInput + generic) with a mapping table
- [x] I/O expander (Arduino / ESP32) with tower lights, required inputs, macro steps
- [x] Backlash test, trace outline, laser / scribe offset measuring
- [x] CLI hardware checks and offline simulate
- [x] Laptop package

---

## 6. History: what the machine runs changed

(Dates are 2026. Rows marked "bench" come from the controller with no motors; the order within a day is approximate.)

| When | Report | Cause | Fix |
|---|---|---|---|
| bench 12-03 | moves at odd speeds | `p4` is a table index, not a period | speed table from the firmware, `index_for` |
| bench 12-03 | long jog crawled | > ~42k steps per `0x1E` | split at 30 000 steps |
| bench | machine braking every ~0.75 s | MyPlasm left RS485 on in the parameter set | PlasmLogic loads its own `0xCD` on connect |
| bench | inputs not updating | the firmware samples inputs only after a parameter set (`0xCD`) | PlasmLogic sends `0xCD` on connect |
| 12-05 | arc volts meaningless | interface counts, not volts | `0xCA` scale from the divider + calibration |
| 12-05 | jog capped at ~700 mm/min | jog not using the Hand (jog) speed | jog runs at each axis's Hand (jog) speed |
| 12-05 | rapids slam to 8000 mm/min | firmware ramp is steep near full speed | per-axis acceleration (mm/s²) and ramp stairs |
| 12-05 | rapid line from W0 to the first path | drawn but never travelled | removed |
| 12-05 | kerf / THC per material | they don't change per profile | moved to the machine settings, with migration |
| 12-06 run 1 | Y and Z backwards | wiring | `invert_dir` on Y and Z |
| 12-06 run 1 | before-fire macro after the torch fired | immediate `0xCF` sent during a queued `0x0A` dwell | waits timed on the PC (Dwell is a host op) |
| 12-06 run 1 | homing switch stays on | switch releases further than the 3 mm back-off | back off until the switch opens (≤ 25 mm) |
| 12-06 run 1 | Output 1 missing / torch button won't turn off | torch and OUT1 pin mixed up with the Plasma Interface | `TORCH` vs pin outputs, `set_torch_now`, OUT1 button + lamp |
| 12-06 run 1 | no arc-out detection | only the 21..199 V flag | arc voltage < 15 V = arc out |
| 12-06 run 1 | scribing at the cut travel height | – | `scriber_travel_height` |
| 12-06 run 1 | W0 marker | not wanted | removed from the canvas |
| 12-06 run 1 | right menu covered | egui side panels grow, CentralPanel overlaps | `fixed_column`, wrapped rows |
| 12-06 run 2 | homing freezes at a proximity switch until bumped | **likely**: `0xC8` with a dry queue leaves "braking" set at rest, so moves are dropped | no `0xC8` at the switch, shorter pieces, Resume + error if stuck |
| 12-06 run 2 | ARC auto restart "doesn't work" | not found; pausing could hang on a stuck braking flag | timeout on pausing; need the log lines from a real arc loss |
| 12-06 run 2 | go-to overshoots 1–2 mm | the counters land exactly; physical cause (steps lost at the stop, or travel per rev) | arrival log line; do the 200 mm distance check |
| 12-06 run 2 | height drawing unreadable with a tall travel height | linear scale | evenly spaced, not to scale |
| 12-06 run 2 | arc volts hidden in the scrolled card | – | ARC V in the status bar |
| 12-08 | no rotate / mirror | – | `Part.rotate` / `mirror` applied in `Part::shape` before placement; closed paths reversed after a mirror |
| 12-08 | pause at the end of a cut, then torch off (blow-out) | planner stops before the torch-off, and the immediate `0xD0` waited for 2 still polls | run-on past the end (`CutParams.run_on`, 2 mm), torch-off sent as soon as the queue is empty |
| 12-08 | torch animation uneven | plate scrolled by X only, readout steps per poll, sparks restarted together | eased XY along the direction of travel, staggered sparks |
| 12-08 | THC only in simulation | – | host THC loop on the controller: THC cuts in ~40 ms pieces, queue ≤ 4, Z correction added per piece (untested on the machine) |

---

## 7. Open items

1. Confirm the homing fix on the machine (proximity switches, Y + A).
2. Get the log of a real arc loss with auto restart on. Check that the restart
   re-fires (cutter needs the start released? delay long enough?).
3. Go-to overshoot: compare the arrival log line with a measurement; check
   travel per rev with a 200 mm jog.
4. THC on the real controller: built (host loop, see section 6), test on scrap and tune (THC speed, deadband, queue depth).
5. Decode the firmware's own probing / homing commands, or keep the host
   versions (see protocol doc, section 11).
6. Capture the original program's USB traffic to settle the unknowns.
