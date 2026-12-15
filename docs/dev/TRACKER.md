# PlasmLogic tracker

One list of what is being built, what needs trying on the machine, and what is
known not to work yet. Updated every build. Newest build first in each section.

Status: `[ ]` to do · `[~]` built, needs testing on the machine · `[x]` done and confirmed

---
- [~] 20c: Probe test moved to Settings -> Functions under Floating head switch: Test button + 'come up' height (off the main page)
- [~] 20c: Homing never refuses silently: not idle / E-STOP / inputs not read / failures show a popup with the reason
- [~] 20c: Homing: Fail after (mm, auto = travel + 50) and Other Y switch within (20 mm): a dead switch stops homing with an error

## Build 19 (Dec 2026) – built, checked in simulation

- [~] Enter works in the Settings password box
- [~] Calibrate (laser / scribe / marker / camera offset) is its own small
      window: right-click the head in the Position card. No longer always
      shown in the card
- [~] Debug (Settings → Software, advanced): a window with the raw controller
      inputs and flags, step counters, limits, expander I/O, flags and the log
- [~] "Open or drop a file" text sits on the bed (moves and zooms with it)
- [x] Same test plate in DXF, PLT, G-code (.tap) and .2d: all four import the
      same (outline, holes, sizes, places within 0.03 mm; automatic test).
      The files are in test-patterns\ to try by hand
- [~] 19b: Expander connects as soon as the port is picked (no Save needed to
      try it; Cancel goes back). The port list refreshes itself. Checked on the
      real ESP32-C3 board (COM5): connects, 6 outputs / 3 inputs
- [~] 19c: Debug window is a test panel: force any controller or expander
      input closed, switch any output (expander: On / Off / Auto, whatever its
      mode), flip every flag, see each rule holding, simulation tests (arc
      out, uneven plate). Forcing inputs only when idle; a job, homing or
      closing the window lets go of everything. Raw numbers and log below
- [~] 19d: No scriber / marker fitted (Settings → Functions): their step lists,
      output and input choices, gamepad actions and "Scribe" small holes are
      not offered (a choice already made stays shown)
- [~] 19d: Closing PlasmLogic while the machine runs asks "Stop and close / Keep
      running"; closing always stops the machine and switches the torch off
- [~] 19d: Crash handling: the machine is told to stop, a crash report is
      saved in %APPDATA%\PlasmLogic, and a message says where it is. Not
      tried with a real crash yet
- [~] 19d: Every session writes a log file (%APPDATA%\PlasmLogic\logs, the
      last 30 kept). Debug window → Open log folder
- [~] 19d: Build number in the title bar
- [x] 19d: Settings saved safely (new file, old one kept as .bak, then
      swapped): a crash or power cut mid-save can't lose them (automatic test)
- [~] 19e: Workshop light theme softened (paper tones, no white cards); new
      "Soft grey" theme between dark and light
- [~] 19e: Macros are buttons with steps and delays: Wait for input and
      IF / ELSE / END IF are no longer offered there (old ones still run,
      marked ⚠ – move them to Logic)
- [x] 19e: Logic: groups can be All (AND), Any (OR), Not all (NAND), None
      (NOR); conditions can be inputs, machine states, flags and now outputs
      (OUT1 / OUT2, expander outputs); "for at least … s" on a rule so a
      flickering switch doesn't set it off (automatic tests)
- [~] 19e: Run-on moved to Cut path, under Lead-out; shown only when the
      lead-out is None (it is only used then). No longer changes with the
      material preset
- [~] 19e: Logo: window / taskbar icon, Settings → Software; PlasmLogic.ico
      (for a desktop shortcut), .png and .svg in the folder
- [~] 19f: THC voltage divider shown the way cutter manuals write it (50:1, not
      1:50; the maths was already right). A warning shows when the divider can't
      read the cut voltages (1:1 stops at ~12 V on the DV input). Still to do:
      the interface's ARC HV RAW 1:1 input (0-300 V) needs its own scale (done in 19h)
- [~] 19g: Height map. Touch off on a grid (points across x along, edge gap,
      job area or whole bed), shown in its own window and on the sheet; jobs
      follow it while cutting (cuts in 5 mm pieces, Z moved by the plate's
      rise; a probe in the job re-anchors it). Map button next to Probe, and in
      the Z right-click menu. Kept between starts. Checked in simulation only
- [~] 19h: THC arc scale now what MyPlasm sends (USB capture): 1:1 = the RAW
      terminal (scale 590, reads to ~250 V), 20:1 = 600, 50:1 = 1500 (50:1 not
      captured), times calibration
- [~] 19h: Height map card in the side bar (put in once next to Torch height),
      Each part area (a grid per part, small parts fewer points), live dots while
      probing, a job won't start if the map doesn't cover it, Scribe / marker
      follow setting, map Stop button
- [~] 19h: Probe: stops at the slats with a warning window (Resume probes
      again); fast part keeps more queued (Z stutter, not checked on the machine)
- [~] 19h: Collision input shows a warning window as well as pausing
- [~] 19h: Z nudge while cutting: Z+ / Z- (buttons, PgUp / PgDn) move the torch
      by the Jog card's "Nudge while cutting" step (0.2 mm) for the rest of the
      job; cuts go out in short pieces so it takes effect soon
- [~] 19h: Debug panel works while a job runs; forced inputs stay through a job
- [~] 19h: Button cards never wider than the side bar; "Take this card off" in
      their right-click menu
- [~] 19h: Simulator: the sheet has a random tilt, bow and heat bumps each start,
      and touch-offs scatter a little
- [~] 19i: Sheet right-click menu grouped: Move here, Path, Part, Material corners,
      Trace, View submenus
- [~] 19i: Probe fast part ramps up and slows down before the slow touch
      (Z jerk), not checked on the machine
- [~] 19i: After homing X / Y the bed is moved to start at 0, so positions
      always read positive, counting up from the home corner
- [~] 19i: Jog card names the axes held to safety speed (not homed)
- [~] 19i: Title 'PlasmLogic' in bold, no diamond; name on the Software page
- [~] 19j: Gentle jog stop capped (Settings: 'Gentle stop at most', 10 mm); a
      short tap stops in a tenth of it; jog pieces short until up to speed, so a
      tap no longer runs on (also less wait on a diagonal)
- [~] 19j: Bed zeroing after homing leaves an unset work origin at 0
- [~] 19j: Move here goes up to the travel height first
- [~] 19j: Probe touches twice (lift 1 mm, must agree within 0.3 mm), else pauses
      with a warning. Settings → sensing
- [~] 19j: Top of slats notes the floating head's switch travel
- [~] 19k: Gentle jog stop only above half the jog speed, distance scaled with
      speed up to the setting
- [~] 19k: Side cards drawn in a fixed-width box: a too-wide row is cut inside the
      card, never pushes it past the side bar
- [~] 19k: Settings → Functions → Height map: touch with (as for cutting /
      ohmic / floating), area, points, edge gap, touches a point (averaged),
      retries, retract between points, touch reach
- [~] 19k: Map coverage = within the touch reach (25 mm) of the touched points:
      a part touched only in its middle no longer counts as covered at its edges
- [~] 19k: First-run setup (units, bed, homing, heads, sensing, plasma); Debug →
      First-time setup runs it again
- [~] 19l: Jog creep: the first 1 mm of a jog goes at 240 mm/min, so a tap moves a
      fraction of a mm; let go within 10 mm it stops at once (no gentle stop).
      Simulator jogs ramp the same way
- [~] 19l: Height map sensing is just Ohmic / Floating head (starts as set for
      cutting); Points only on the card
- [~] 19l: Languages (Settings → Software): Español, Français, Deutsch, Português,
      Italiano, 中文 for the main screen (toolbar, cards, Start/Pause/Stop,
      sheet menu, setup). Settings pages and messages still English
- [x] 19m: Checked on the machine (user): jog taps, probe Z jerk, double touch, height
      map (40 mm slope), Z nudge, side cards, Move here lift, collision, first run
- [x] 19m: 50:1 arc scale confirmed by capture: 750 at 50% calibration = 1500
- [~] 19m: Position readouts count up from the home corner (Settings → Machine →
      Homing, on by default); right-click menu coordinates too
- [~] 19m: 'Controller locked' + Unlock in the status bar when idle with the brake held
- [~] 19m: Height map 'Bigger' button (the icon showed as a box)
- [~] 19m: Arrow keys through a long drop-down / list scroll it along
- [~] 19m: Languages taken out again (only English until a full, checked translation)
- [~] 19n: Name shown as PlasmLogic (no space)
- [~] 19n: Voltage ratios only 1:1 (RAW), 20:1, 50:1 (the ones captured)
- [~] 19n: Right-click the sheet: Remove height map
- [~] 19n: Scriber / marker follow the map: two settings, Settings → Functions only
- [~] 19n: Probe input selectable (Material detect by default); External probe (own
      input and offset) as a height map Touch with choice
- [~] 19n: THC target shows '0 = store from the next cut'
- [~] 19n: Park positions (Settings, F-keys, tooltips) count from the home corner too
- [~] 19n: docs/DEFAULTS.txt: every first-install default, to edit
- [~] 19o: Z never driven past the top of travel once homed (jobs, height map, go-to);
      probe refuses to start if its input already reads closed at the top
- [~] 19o: Ohmic through the Plasma Interface (RS485 flag 0x800, config 0x10000),
      as the capture of MyPlasm showed; Material detect stays for the floating head
- [~] 19o: Touches a point = total touches (was doubled); averaged
- [~] 19o: Height map touches the middle first: that is the material height (work Z 0)
- [~] 19o: THC on: height map off (no probing, not followed)
- [~] 19o: Map card button says Options
- [~] 19p: Expander shows its name (BOARD_NAME) and firmware (FIRMWARE + chip, new FW line in the sketch)
- [~] 19q: Smooth jog: velocity streamed in 50 ms pieces, ~0.15 s queued; a new direction
      (second key, stick) bends toward it at the axes' acceleration - no stop
- [~] 19q: Gamepad stick jogs at any angle (snaps within 6° of an axis), speed by how far
      it is pushed (squared, fine at the start)
- [~] 19q: Jog slows to rest at soft limits per axis
- [~] 19r: Torch view: probing / touching below the old work Z 0 draws the material at the tip
- [~] 19r: THC chart in Tools only with THC ticked
- [~] 19r: Expander 'Needed for jobs': no start unless connected; pauses if lost while cutting
- [~] 19r: Settings open without the password; it is asked only for Advanced settings
      (and the password field moved there); F-keys tab is advanced only
- [x] 19s: FIXED freeze: several step jogs pressed while moving looped for ever when replayed
      at rest (each went straight back on the waiting list). Now they run one after another.
- [~] 19t: Step jog presses while the machine is still moving are ignored
- [ ] 19t: Step jog freeze still there on the machine (not in simulation) - 19u logs it
- [~] 19u: Freeze watchdog: [freeze] / [slow] lines in logs\PlasmLogic <date>.log say what the controller thread was doing
- [~] 19u: Torch view drawn against the real plate: simulator's plate, else the last probe (+ height map
      while a job follows it); the tip is never drawn inside the material; arc ends on the plate
- [~] 19u: Settings: Back off after a touch (was a fixed 3 mm)
- [x] 19v: FIXED power cut: the controller restarted without our parameter set, so its inputs
      stopped updating and E-STOP stayed 'pressed' (Unlock refused until USB replug). PlasmLogic now sees
      the restart (flag 0x100000 gone), connects again by itself and says so
- [~] 19v: No collision warning while E-STOP is active (a power cut drops every input at once)
- [x] 19w: FIXED grinding / lost steps after a power cut: the speed offset (0xCE) MyPlasm
      had left at 0 was gone; PlasmLogic now sends 0xCE 0 with every parameter set. Homing (slow) was fine.
- [~] 19x: Expander sketch 1.2 sends the Arduino IDE board (BD line: ARDUINO_BOARD on ESP32,
      named from ARDUINO_AVR_* on Uno/Nano/Mega/Leonardo/Micro/Pro); PlasmLogic shows 'board: Nano', nothing if none
- [~] 19y: FIXED torch view: the plate stuck to the torch. Work Z 0 not set sits at the top of travel (Z 0),
      so the torch was always 'below' it and 19u drew the plate at the tip. Now only while probing / touching;
      otherwise a plate above the torch is ignored and the top of the slats is drawn
- [~] 19z: .2d files were 10x too big: MyMiniCAD counts in 0.1 mm (Rotary_80x80.2d is 3200 wide = 320 mm round an 80 mm tube)
- [~] 19z: Torch view: on the way down to probe the torch is in the air; it meets the plate only when the probe input closes
- [~] 20a: Expander output / input names: full-width boxes (the grid was squeezing them to a few letters)
- [~] 20b: Probe test: Test button on the Torch height card (and Z right-click): probe, then lift Settings -> Functions -> Probe test: lift (10 mm) above the plate, to measure and check the correction

## Build 18 (Dec 2026) – built, checked in simulation

- [~] Fixed: jogging onto / past a limit switch. A switch that closes while an
      axis moves blocks that way until it opens, whichever end it is set up
      as (one input on both ends, not homed, included)
- [~] Soft limits only count once the axis is homed, and now hold go-to /
      step moves too (they only held continuous jogs)
- [~] Homing puts the home switch the homing back-off outside the bed: after
      homing the machine rests on the edge of the bed, not on the switch.
      NOTE: positions after homing move by the back-off (3 mm) – re-check
      park positions / work origin
- [~] Bed can be made to start at 0 (Machine → Bed size → "Start the bed at
      0"); Find max bed size now saves it starting at 0 and turns soft limits
      on. Positions read positive whatever the home corner
- [~] Find max bed size on the Machine tab; it keeps backing off until the
      switch opens (up to 25 mm) and uses the homing back-off
- [~] Gentle jog stop (Machine → Limits, on by default): letting go slows down
      at the axes' acceleration; jogs slow down into the soft limits. Limit
      switches, STOP and E-STOP still stop at once
- [~] Speed readout works on the machine (was F 0 while jogging)
- [~] Limit switches moved under Inputs (Electronics, left column), compact
- [~] "Top of slats" Set here button on the Machine tab (also still on a
      right-click of Z)
- [~] E-STOP lock: change the E-STOP input NC / NO from the lock screen, or
      open Settings over it
- [~] Keys: held keys and combinations (Ctrl, Alt, Shift, Ctrl+8, Space…),
      set when you let go
- [~] Buttons light up when a key, the gamepad or an input presses them
      (jog arrows, START / PAUSE / STOP, F-keys, macros, button cards)
- [~] Arrow keys / Tab through a menu or list scroll with it; while a menu
      is open the arrows don't jog. Esc closes an open menu (and Settings,
      if nothing was changed)
## Build 17 (Dec 2026) – built, checked in simulation

- [~] Nesting reworked: stays inside the outline as marked (a notched
      offcut no longer gets filled in), inside the reach of every head in
      use (soft limits less the safety margin), lead-ins and run-on kept
      inside and clear of other parts. Edge cells only half inside no
      longer count. Round gap (tighter), "Very fine" accuracy
- [~] Nesting options: turn step (none, 180, 90, 45, 15, 5, 1°), "Try every
      way – keep the best" (rows / columns × placing order), placing order
      (biggest, longest, as listed). Warns if a lead-in ends up past the edge
- [~] Status bar shows LIMIT X− etc. when a limit switch is closed, and
      "Soft limit" when at one (not while homing; Z at the top not shown)
- [~] Keyboard keys can be changed: Settings → Controllers → Keyboard. Jog
      X / Y / Z keys (e.g. numpad 8 / 2 for Z) and a torch key (none by
      default)
- [~] Home both Y motors together: each stops at its own switch (squares
      the gantry). On by default; untick to do one side at a time
- [~] A job always starts with the torch off (a manual fire is switched off)
- [~] Fixed: changing a path's layer (to scribe, marker or off) moved the part
- [~] "Plasma while held" is now "Torch on (hold button)"; "Reset this
      contour" replaced by "Undo pierce point / lead side changes", only
      shown when there is one
## Build 16 (Dec 2026) – built, checked in simulation

- [~] Side cards can be moved: Settings → Software → Edit layout (advanced
      only, so it can be locked). Drag a card's bar, or ▲ ▼ ⇄ ✕; "+ Add card"
      at the bottom of each side. "Standard layout" puts them back
- [~] Button cards of your own: switch OUT1 / OUT2, expander outputs, flags,
      run macros or F-keys. Buttons per row and height set per card; on =
      green. As many cards as you like, on either side
- [~] Double-click a work coordinate to type it (Enter sets it, Esc / click
      away cancels)
- [~] Nest parts in the material (right-click the sheet, needs the material
      corners): true shape on a 1–2 mm grid, gap, edge margin, corner, rows /
      columns, turns, all or selected parts, groups stay together. Parts
      that don't fit go to layer "Not nested" (off), right of the material.
      Ctrl+Z undoes it. Holes in parts are not used yet
- [~] Fixed: a keyboard jog could keep going after a menu or text box took
      the keyboard (or the window lost focus): it now stops
- [~] New layer name typed in its own small window (the menu closed on the
      first click)
- [~] Marker / scribe check also happy with an output "On during work" (or
      an expander output set to Running)
- [x] Torch view: arc about 10 mm long; sparks up and down off the plate,
      only when the arc reaches it
- [x] Software tab: "Only the everyday settings" note gone; Experimental is
      now "Testing" (for testing limits, switches and inputs)
## Build 15 (Dec 2026) – built, checked in simulation

- [~] Pause while scribing / marking switches that output off (back on at
      Resume). STOP switches every job output off (not the air), and the
      expander outputs the job switched on
- [~] Jobs and macros that use expander outputs / inputs don't start unless
      the expander is connected
- [~] Marker / scribe output check also counts an output (or expander
      output) switched in their "Before" steps
- [~] Right-click a line → Layer: move this path, the part or the selected
      parts to another layer, or a new one. Saved with the workspace
- [~] Off layers show as grey lines (right-click them to change layer)
- [~] Lines out of their head's reach are drawn red where they go out
- [~] Safety margin (Settings → Machine → Limits, 5 mm): head areas, the red
      lines and the warnings stay this far inside the soft limits
- [~] Material corners (M): right-click → Mark corners with Torch / Laser /
      Camera
- [~] Click empty sheet: nothing selected
- [~] Settings: Gamepad + Jog wheel now one tab, "Controllers". "Add a flag".
      Deleting a flag that rules or macros use asks first. Macros on the left
      of I/O & macros. Camera zoom on the Camera tab
- [~] Settings password (Software tab). Empty = none. Forgotten: delete the
      settings_password line in machine.toml
- [~] Paths range box hidden: right-click the Program card to show it (it
      shows anyway while a range is set)
- [x] Torch view: floating head drawing gone; more, shorter plasma sparks
## Build 14 (Dec 2026) – built, checked in simulation

- [~] Marker head: its own offset, heights, output, macros, gamepad / input
      buttons and calibrate, same as the scriber. Layers: Plasma / Scribe /
      Marker / Off
- [~] Scriber and Marker on / off (Settings → Functions): off = their
      layers are left out and not offered
- [~] Head work areas: right-click the sheet → Show head work areas (each
      head's reach and the area safe for all). Start warns when a path is
      outside what its head can reach
- [~] Z counts from the home switch like Mach (0 at the top, down is
      negative). Old settings are converted on loading. Work Z still counts
      up from the plate. Home Z once after updating
- [~] Right-click the Z readout: Probe, Set work Z 0 here, Lowest Z here
      (top of slats)
- [~] Z count kept high: after homing Z and on connect the Z counter is
      renumbered (0x06) so 0 is the lowest Z. After a power cut too
- [~] Z reverse now done in the controller (like MyPlasm), not in PlasmLogic
- [~] THC run by: Software (as before) or Controller (new, not tried on a
      machine): cuts go as XY-only moves (0x01), the controller moves Z.
      Anti-dive holds it in corners. Pauses if Z goes too far from the
      cut height (Settings → Electronics). Needs the Plasma Interface
      torch and a target voltage; not with two Y motors
- [~] Ohmic / floating head shown in the torch view while probing
- [x] Limits moved into Electronics. "My switches" renamed Flags
- [x] Transfer height max removed: always fires at the pierce height
- [x] Fixed: path stayed red after a stop and filled in as the head moved
      (a go-to after the stop was read as job progress)
- [x] Arc lost screen: "Arc went out. Job paused. Check consumables, air and
      ground clamp, then Resume." (also when restarts run out)

## Build 13 (Dec 2026) – built, checked in simulation

- [~] Position kept after a reconnect, a restart of PlasmLogic or a power cut
      (saved in position.toml). Controller stayed on: position and homing
      kept. Controller was off: position kept, home to be sure
- [x] Firmware THC worked out from the decompile (../PROTOCOL.md 8.1).
      Not switched on yet: it would drive Z the wrong way with Z "reverse"
      ticked, never goes below the power-on Z, and queued moves undo it

## Build 12 (Dec 2026) – built, checked in simulation

- [x] Fixed crash typing a scale (1 % on the way to 10 %): kerf offset of tiny shapes. Scale and W / H apply on Enter
- [x] Status messages short and plain (camera, gamepad, pendant, arc, limits, lowest Z)
- [x] Workshop light reworked for contrast (darker status / axis / lead colours); Orange & grey and Steel blue get stronger text, borders and grid

## Build 11 (Dec 2026) – built, checked in simulation

- [x] Lowest Z = Z soft limit min: jobs, macros, go-to moves and the probe
      never take the torch below it (logged when a height is held there)
- [x] Camera comes back by itself after it is unplugged / plugged in
- [x] Jog wheel (beta) on its own tab and its own USB controller (works
      next to a gamepad): device, wheel axis or pulse buttons, Listen
- [x] Trace paths: dry run along every path (cut order, cut speeds), torch
      off, at travel height; start path and Paths range apply
- [x] Pause mid-cut: RESUME asks "From here" (up, probe again, pierce, carry
      on) or "Start the path again"; switch / gamepad resume = From here
- [x] Fixed: the jog wheel's empty button slots stopped settings saving
## Build 10 (Dec 2026) – built, checked in simulation

- [x] THC: target or THC on/off changed mid-cut is used at once (all cuts
      can take height control; it runs while THC is ticked)
- [x] THC target 0 V: taken from the arc once it settles and put in the
      target box
- [x] Arc lost without auto restart, auto restarts used up, or no arc at
      the pierce: a warning window (and a beep), not only a log line
- [x] ARC auto restart counts per contour; "Also limit restarts per job"
      tick box (off by default)
- [x] Fixed wrong text: THC does work on the real controller
- [x] "Allow motion" only shown with Advanced settings
- [x] FEATURE STATUS.txt: every part of the program and whether it works
## Build 9 (Dec 2026) – built, checked in simulation

- [x] Clicking where parts overlap (one in another's hole) picks the part
      with a line nearest the mouse
- [x] Shift + drag box: only parts wholly inside the box are selected
- [x] Parts · cut order list taller (about 12 rows before it scrolls)
- [x] Air solenoid: "Air off after" / "Air before first pierce" removed
      (the plasma does its pre/post-flow; use macro steps for anything else)
- [x] Logic: My switches name box wider; no dark box behind the rules;
      the check-settings rule is there from the first start (once)
- [x] Macro steps: "Set my switch", and IF can test one of my switches
- [x] Limits: OPEN / CLOSED fixed width; clearer text about home switches
- [x] Find max bed size: needs homing and switches at both ends; homing
      speed; Settings closes and a small window follows it (position,
      switches found); asks "Save this as the bed size?" at the end;
      nearer (home) end first; switch that stays closed backs off further
- [x] Advanced settings tick box (Software): off = only F-keys, Gamepad,
      Camera, Software shown
- [x] Camera unplugged: one short line (full text on hover)
- [x] Settings text rewritten in places
- [x] Mark material corners with M (where the snap head points); outline
      and size on the sheet; right-click to undo / clear; saved in workspace
- [x] "Min. travel height": Z already higher stays, the machine moves at once
## Build 8 (Dec 2026) – built, checked in simulation

- [x] Lead-out back right at the end of the cut (as in build 6), then the
      run-on goes on straight past it; closed shapes WITHOUT a lead-out go
      round over the start. No second (blue) lead-out at the start any more
- [x] Camera: open / closed, docked or window position and zoom remembered
- [x] Toolbar: Log after Camera; Workspace menu (Save / Open workspace…)
- [x] Settings tabs: … I/O & macros, Logic, F-keys, Expander, Limits …
- [x] Homing (simulator): axes go green only when homing has finished;
      Home X / Y / Z on the I/O card act as the switches while it homes
- [x] Limits: backup inputs removed; OPEN in capitals; bed size shown;
      "Find max bed size"; one input on both ends of an axis: once homed
      the position says which end, so you can jog away from it
- [x] Logic: My switches (your own on / off variables: rules set and test
      them, click to switch by hand); states Macro running, First job since
      power on, A limit switch closed, Controller connected
- [x] Warning screens: blue / amber / red, OK or RUN / STOP (pauses the job;
      RUN carries on, STOP stops), show the material, beep, close by itself
- [x] Ready-made rule: check the settings before the first job (RUN / STOP)
- [x] Logic page easier to read; warning screens further down
- [x] Right-click a path: Ignore path (dashed, not cut) / Enable path
- [x] Groups: select several → right-click Group (Ctrl+G), Ungroup
      (Ctrl+Shift+G); clicking one selects the group
- [x] Break apart: into shapes (outline + its holes) or every path
- [x] Shift + drag on the sheet: box select (Ctrl+Shift adds)
- [x] Right-click a part → Trace → Torch / Laser / Camera
- [x] Job tab: W / H with a padlock (unlocked: set on their own at 0 / 90 /
      180 / 270°; "1:1" back); Snap to sits above the reference point;
      Drawing 0,0 removed
- [x] Last job comes back when PlasmLogic starts (last_job.mpw)
## Build 7 (Dec 2026) – built, checked in simulation

- [x] Trace outline (and macros / probe / park) no longer light the job's
      paths up: a part no longer flickers white / red during a trace
- [x] Run-on on closed shapes (circles too): follows the line round again
      over the start for the run-on distance, then the lead-out (turned to
      fit) – no more shooting straight off into the part
- [x] Logic rules see an input change while the machine is still moving,
      before the input's own action (e.g. Input 1 = Stop): "Moving AND
      Input 1 ON → stop + warning" now shows the warning mid-job
- [x] Limits always on (no checkbox). The home switches are the limit
      switches on the home side (shown as "home: Home X" etc.); pick inputs
      only for the other ends. The page says plainly that homing is separate
- [x] Camera picture right-click: zoom 1× / 2× / 5× / 10× about the
      crosshair (Shift+click still sets the crosshair)
- [x] Material card right-click: where the presets, this preset, the last
      cut settings and machine.toml are; click to open the folder
- [x] Cut settings remembered between runs (last_cut.toml): leads, kerf
      offset, speeds, heights, run-on… Picking a material preset keeps the
      Cut path choices (leads, kerf offset, direction, small holes)
- [x] Cut path tab (leads, kerf width / offset…) works with no file loaded
## Build 6 (Dec 2026) – built, checked in simulation

- [x] Position card: Head point row wraps, so the zero buttons stay in view;
      "Zero XY" and "Go to X0 Y0" removed
- [x] Large-button groups (park / F-keys, outputs, macros) run down in rows
- [x] Snap head, head point and trace head remembered (machine.toml)
- [x] Camera on the sheet (cyan frame with a +); parts snap to it like the
      torch and laser
- [x] Trace outline with torch, laser or camera (only the ones set up)
- [x] Logic rules nested: conditions on inputs and machine states (idle,
      moving, jogging, homing, probing, job running, cutting, paused, job
      starting / resuming, job finished, E-STOP, homed) in all-of / any-of
      groups; rules inside rules (layers); actions: don't start, pause,
      stop, warning, OUT1/OUT2, expander output, macro. New rules open
      unfolded, existing ones folded. Build 5 rules carry over
- [x] "Paths" range on the Program card (1-5, 7, 10, like printing);
      right-click "Cut path N only (again)"
- [x] Limit switches (Settings → Limits): X−, X+, Y−, Y+, Y2−, Y2+, each with
      a backup input (expander); stop + block moves onto a closed one;
      "Measure the travel" → biggest sheet, "Use as the soft limits"
- [x] Expander settings show the board's output / input count; rows past it
      greyed ("not on this board"), + buttons capped
- [~] Camera: picture only (buttons gone); right-click it for exposure,
      focus, white balance… (auto / value, saved); the same in Settings →
      Camera
- [~] Camera dock: drag the window onto the left or right column (a bar
      shows where), drag the card's title out to float it; right-click
      menu: Window / Left / Right

## Build 5 (Dec 2026) – built, checked in simulation

- [x] Sim speed starts at 1×
- [x] "Set work origin here" removed from the right-click menu
- [x] Right panel covering the screen: fixed for good (each column draws in
      a fixed-size area; nothing inside can widen the panel)
- [x] Left panel order: Position, Jog, Torch height, Tools (THC, park /
      F-keys, outputs, macros); I/O folded at the bottom
- [x] Right-click a card (Jog, Torch height, Tools): show / hide parts;
      macros / F-keys / outputs as a list or large square buttons (saved)
- [x] F-keys settings: fixed-width rows (also the park start / finish rows)
- [~] Park F-keys F1–F12: off / park position / macro; keyboard key and Tools
      buttons; old F1–F4 carry over
- [~] Torch height card: Z and Material Z only; Probe button (slow search
      down from where the torch is, sets Material Z and work Z 0, then
      travel height)
- [~] Macro IF / ELSE / END IF on controller or expander inputs; Pause /
      Stop / Show warning steps (indented in the editor)
- [~] Input rules (Settings → Logic): block start/resume of torch jobs,
      pause / stop a running job, show a warning screen
- [~] Custom warning screens: any number, collapsible list, "Show it" preview
- [~] Gamepad axis mapping (any axis → jog X/Y/Z, invert, live bars)
- [~] Jog wheel (MPG): wheel axis or +/- click buttons, axis and step buttons
- [~] Webcam: Camera button, crosshair + circle, crosshair offset
      (Shift+click), flip / turn, camera offset; Camera head point (Zero XY,
      Calibrate, snap, "Torch to crosshair")

## To test on the machine

Build 11
- [~] Lowest Z: set it, try a macro Z below it
- [~] Camera unplug / plug back in
- [~] Jog wheel pendant on its own
- [~] Trace paths
- [~] Pause mid-cut (scrap): both RESUME choices

Build 10
- [~] THC: change the target mid-cut (scrap); 0 V fills in the target
- [~] Pull the ground clamp mid-cut (scrap): warning window shows

Build 9
- [~] Find max bed size on the machine: both ends of X and Y found
- [~] Min. travel height: start with Z high, no drop before the first move

Build 8
- [~] Check-settings rule: first job after switching on asks RUN / STOP
- [~] One switch input on both ends of X: homed, jog away after it trips
- [~] Find max bed size (slow, hand on E-STOP)
- [~] Lead-out on a circle: starts at the end of the cut, no notch

Build 7
- [~] Circle with a lead-out and run-on 2 mm: goes round over the start,
      then off on the lead-out; no notch
- [~] Home X / Y switch pressed by hand while jogging away from home →
      STOP (the home switches are limits now, outside homing)
- [~] Logic rule "Moving AND Input 1 ON → stop + warning" mid-job

Build 6
- [~] Limit switches: close each by hand → STOP and the jog the other way
      works; the expander backup trips it too
- [~] Measure the travel (slow first, hand on E-STOP), compare with a tape
- [~] Webcam controls: exposure / focus to manual and back to auto; they
      come back after restarting PlasmLogic
- [~] Camera docked in a column, and the right-click controls there
- [~] A nested rule, e.g. While cutting → Air OFF → pause + warning

Build 5
- [~] F1 / F2 … on the keyboard park the head (Z up first, then X/Y)
- [~] Probe button with the ohmic / floating switch: start ~10–20 mm above
      the plate; check Material Z and that work Z 0 is on the plate
- [~] Input rule on the air pressure switch: job refused while off; pull the
      air mid-job (scrap) → pauses + warning; Resume refused until back on
- [~] Macro with IF on an input on the real controller (Pause step, Resume)
- [~] Xbox pad with the new axis mapping; a USB jog-wheel pendant if you have one
- [~] Webcam: picture, crosshair, calibrate the offset, Zero XY at crosshair

Build 4
- [~] Rotate / mirror parts (Job tab, right-click a part)
- [~] Run-on past the end of a cut, then torch off, then Z up (no blow-out notch)
- [~] Torch-off without the pause at the end of the cut
- [~] THC on the controller (scrap first): auto target, fixed target ±5 V,
      corners (anti-dive), off the plate edge, pause/resume mid-cut,
      cut speed unchanged
- [~] Torch height card smooth on a diagonal cut (sim, uneven plate)

Build 3
- [~] Material detect closed: Z stops and can't be driven lower
- [~] Manual torch goes off when the arc goes out; flame follows the arc

Build 2
- [~] Homing on the proximity switches (Y + A) – no freeze at the switch
- [~] ARC auto restart: send the log lines from a real arc loss
- [~] "Move torch here": compare the "Arrived at…" log line with a tape
- [~] 200 mm X distance check (travel per rev)

## Known issues / not built yet

- Webcam picture only checked with the decoder tests; no camera was tried
  here. MJPEG / YUYV / NV12 cameras should work; others may not
- Jog wheel moves the head in steps when the machine is free (no
  continuous wheel streaming yet); the "jog wheel" pendant itself untested
- Probe search goes at most detection height + 25 mm below where it starts
- Camera controls set while the picture runs; if the driver won't share the
  camera the picture blinks off for a moment on each change. Untried on a
  real camera
- Measure the travel reads the position ~10 times a second on the
  controller: at 600 mm/min that is about ±1 mm. If the controller stops
  at its own soft limit first, turn soft limits off to measure
- Card right-click menus are on Jog, Torch height and Tools (not Position,
  Program, Material yet)

- THC on the controller: no plate model (chart shows tip and volts only), no
  kerf-crossing lock, correction is not kept across a pause, poll-rate limited
- Rotation of an "as drawn" placed part turns about the drawing origin
- Firmware's own probing / homing commands not decoded (PlasmLogic does both itself)
- USB traffic of the original program never captured
- No language packs yet (waiting for which languages)
- No A / rotary axis
