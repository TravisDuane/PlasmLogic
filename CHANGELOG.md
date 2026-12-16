# Change log

Newest first. Build 19 had many small updates (19b to 19x), listed one by one.
Everything is checked in simulation first; "(tested on the machine)" marks
what has been confirmed on the real machine.


## BUILD 23 (16 Dec 2026)

### 23
- Side buttons (macros, outputs, button cards) line up in even rows. All squares the same size; long names cut short with "...", the tip has the whole name.
- Macros: Home step, Z / X / Y / XY / XYZ (all). The next step waits until homing is done. Macro buttons only, not the before / after cut steps.
- Height map: whole bed option removed. Job or each part. A saved whole bed setting goes back to Job.


## BUILD 22 (15 Dec 2026)

### 22
- Homing: if the controller doesn't carry out a move (right on the switch at power-up), it backs away 10 mm more and tries that axis again, twice at most. Settings -> Machine -> Homing -> If a move fails, back away.
- Simulation starts where the head was last, not at 0,0.
- Work X / Y under the drawing count from the home corner like the Position card (Y was negative).
- Controller switched off with E-STOP locked: the simulation isn't locked any more. It locks again when the controller comes back.
- Debug window stays usable over the E-STOP screen. Opening the E-STOP input there unlocks the simulation.
- Jog: optional Torch button in the middle (right-click the Jog card). "Z nudge while cutting". Key names removed.
- Sim speed snaps to 1x, with a 1x button.
- Right-click a position: Go to (checks soft limits and homing), Set work X / Y 0 after homing, Show inch / mm.
- Set work X / Y 0 after homing is also in Settings -> Machine -> Homing.


## BUILD 21 (15 Dec 2026)

### 21
- Renamed to PlasmLogic. Settings move across from %APPDATA%\MyPlasm-NG to %APPDATA%\PlasmLogic by themselves.
- First run copies MyPlasm's materials (store\par_*) from its install folder.
- Height map is beta and off until ticked: Settings -> Functions -> Height map (beta).
- THC marked beta in the Torch height card and in Settings.
- Removed the "Who can change what" heading in Settings -> Software.


## BUILD 19 (10-13 Dec 2026)

### 20c
- Probe test moved to Settings -> Functions, under Floating head switch: Test, and how high it comes up.
- Homing shows a popup when it doesn't start or fails, with the reason.
- Homing: Fail after (Settings -> Machine -> Homing) and, with two Y motors, Other Y switch within (20 mm). A switch that never closes stops homing with an error.

### 20b
- Probe test: probes, then lifts a set height above the plate. Measure the gap to check the correction.

### 20a
- FIXED: Expander output and input names were cut to a few letters.

### 19z
- FIXED: .2d files opened 10 times too big. Cause: MyMiniCAD saves in 0.1 mm.
- Torch view: on the way down to probe the torch stays in the air until it touches.

### 19y
- FIXED: torch view plate stuck to the torch. Cause: with work Z 0 not set, the plate
  sat at the top of Z travel, so the torch always read below it. The plate now only
  follows the tip while probing or touching.

### 19x
- Expander sketch 1.2 sends the board picked in the Arduino IDE. Settings ->
  Expander shows "board: Nano" etc., or nothing if the sketch doesn't send one.

### 19w
- FIXED: grinding and lost steps after a power cut (tested on the machine).
  Cause: the controller lost a speed offset MyPlasm always set to 0; moves ran
  too fast and the motors stalled. PlasmLogic now sets it every time it connects.

### 19v
- FIXED: after a power cut the machine stayed stuck on E-STOP until the USB was
  replugged. Cause: the controller forgets its settings at power-off and stops
  reading inputs. PlasmLogic now sees the restart and connects again by itself.
- No collision warning while E-STOP is active.

### 19u
- Freeze watchdog: writes [freeze] / [slow] lines to the log to track down the
  step-jog freeze.
- Torch view drawn against the real plate: the tip never goes inside the
  material, and the arc ends on the plate.
- Settings: "Back off after a touch" (was a fixed 3 mm).

### 19t
- Step-jog presses while the machine is still moving are ignored.

### 19s
- FIXED: freeze when pressing several step jogs while moving. Cause: the
  waiting jogs kept putting themselves back on the list and looped forever.

### 19r
- Torch view: the material is drawn at the tip while probing.
- THC chart in Tools only shows when THC is ticked.
- Expander "Needed for jobs": a job won't start unless it is connected, and
  pauses if the board is lost while cutting.
- Settings open without a password; it is only asked for Advanced settings.
  F-keys tab is advanced only.

### 19q
- Smooth jog (tested on the machine): a second key or the stick bends the
  move toward the new direction without stopping (speed sent in 50 ms pieces).
- Gamepad stick jogs at any angle; speed follows how far it is pushed.
- Jog slows to a stop at the soft limits.

### 19p
- Expander shows its name and firmware version (from the sketch).

### 19o
- Z is never driven past the top once homed (jobs, height map, go-to). Probe
  won't start if its input already reads closed.
- Ohmic through the Plasma Interface, as MyPlasm does it.
- "Touches a point" is the total touches (it was doubled).
- Height map touches the middle first and uses it as the material height.
- THC on = height map off.
- Height map card button says Options.

### 19n
- Name shown as PlasmLogic.
- Voltage ratios: 1:1 (RAW), 20:1, 50:1 only.
- Right-click the sheet: Remove height map.
- Scriber / marker follow the height map (settings).
- Probe input can be picked; external probe option for the height map.
- THC target shows "0 = store from the next cut".
- Park positions count from the home corner.
- DEFAULTS.txt: every first-install default.

### 19m
- Tested on the machine: jog taps, probe, double touch, height map, Z nudge,
  side cards, Move here, collision, first-run setup. 50:1 arc scale confirmed.
- Positions count up from the home corner.
- "Controller locked" + Unlock in the status bar.
- Arrow keys scroll long lists.
- Languages taken out again (English only until a checked translation).

### 19l
- Jog creep: the first 1 mm of a jog is slow, so a tap moves a fraction of a mm.
- Height map senses with Ohmic or Floating head.

### 19k
- Gentle jog stop scaled with speed.
- Side cards never push past the side bar.
- Height map settings (sensing, area, points, edge gap, touches, retries...).
- First-run setup (units, bed, homing, heads, sensing, plasma).

### 19j
- Gentle stop capped; a short tap stops quickly.
- Move here goes up to the travel height first.
- Probe touches twice and must agree, else pauses with a warning.

### 19i
- Sheet right-click menu grouped into submenus.
- Probe ramps up and slows down before the slow touch (less Z jerk).
- Bed starts at 0 after homing, so positions read positive.
- Jog card says which axes are held to safety speed (not homed).

### 19h
- THC arc scale matches MyPlasm (from the USB capture).
- Height map card, a grid per part, live dots while probing; a job won't start
  if the map doesn't cover it.
- Probe stops at the slats with a warning.
- Collision input shows a warning as well as pausing.
- Z nudge while cutting (buttons, PgUp / PgDn).
- Simulator sheet has a random tilt, bow and bumps.

### 19g
- Height map: touch off on a grid, jobs follow the plate while cutting.

### 19f
- THC voltage divider written as cutter manuals do (50:1); warning when the
  divider can't read cut voltages.

### 19e
- Workshop light theme softened; new "Soft grey" theme.
- Macros are simple buttons with steps and delays; conditions moved to Logic.
- Logic groups: All / Any / Not all / None; conditions on outputs too;
  "for at least ... s".
- Run-on moved under Lead-out.
- Logo and icon.

### 19d
- No scriber / marker fitted: their options are hidden.
- Closing PlasmLogic while running asks first and always stops the machine.
- Crash reports and a log file every session.
- Build number in the title bar.
- Settings saved safely (a crash mid-save can't lose them).

### 19c
- Debug window as a test panel: force inputs, switch outputs, flip flags,
  simulation tests.

### 19b
- Expander connects as soon as the port is picked (tested on the ESP32-C3).

### 19
- Enter works in the password box.
- Calibrate is its own window (right-click the head).
- Debug window (raw inputs, flags, counters, log).
- Test plate in DXF, PLT, G-code and .2d all import the same.


## BUILD 18
- FIXED: jogging onto / past a limit switch.
- Soft limits count once homed and hold go-to and step moves too.
- Homing backs off the switch so the machine rests on the bed edge.
- Bed can start at 0; Find max bed size on the Machine tab.
- Gentle jog stop.
- Speed readout works on the machine.
- "Top of slats" Set here button.
- E-STOP lock screen: change NC / NO, open Settings.
- Keys: held keys and combinations; buttons light up when pressed.
- Arrow keys / Tab through menus; Esc closes them.

## BUILD 17
- Nesting reworked (stays in the outline, inside each head's reach, leads kept
  inside); turn steps, "Try every way", placing order.
- Status bar shows closed limit switches and soft limits.
- Keyboard keys can be changed (Settings -> Controllers -> Keyboard).
- Home both Y motors together (squares the gantry).
- A job always starts with the torch off.
- FIXED: changing a path's layer moved the part.

## BUILD 16
- Side cards can be moved and added (Edit layout).
- Button cards of your own (outputs, flags, macros, F-keys).
- Double-click a work coordinate to type it.
- Nest parts in the material.
- FIXED: keyboard jog kept going after a text box took the keyboard.
- Torch view: shorter arc, sparks only when the arc reaches the plate.

## BUILD 15
- Pause switches the scribe / marker output off; STOP switches job outputs off.
- Jobs and macros using the expander need it connected.
- Right-click a line -> Layer; off layers shown grey.
- Out-of-reach lines drawn red; safety margin inside the soft limits.
- Mark material corners with torch / laser / camera.
- Settings password; Gamepad + Jog wheel on one Controllers tab.

## BUILD 14
- Marker head (offset, heights, output, macros, calibrate).
- Scriber / marker on / off.
- Head work areas on the sheet; warns when a path is out of reach.
- Z counts from the home switch like Mach (0 at the top).
- Right-click Z: Probe, Set work Z 0, Lowest Z here.
- THC can be run by the controller (not tried on the machine).
- Arc lost screen with what to check.

## BUILD 13
- Position kept after a reconnect, restart of PlasmLogic or power cut.

## BUILD 12
- FIXED: crash typing a scale. Cause: typing 10 % passed through 1 %, and the
  kerf offset of a part that small failed.
- Short, plain status messages.
- Light themes with better contrast.

## BUILD 11
- Lowest Z: nothing takes the torch below it.
- Camera comes back by itself after being unplugged.
- Jog wheel on its own USB controller.
- Trace paths: dry run along every path, torch off.
- Pause mid-cut: resume "From here" or "Start the path again".

## BUILD 10
- THC target / on-off changes take effect mid-cut.
- THC target 0 V: taken from the arc.
- Arc lost / no arc: warning window and beep.
- Auto restart counts per contour.
- FEATURE STATUS.txt.

## BUILD 9
- Clicking overlapping parts picks the nearest line.
- Shift + drag box select; longer cut order list.
- Air solenoid extras removed (plasma does its own flow).
- Macro "Set my switch"; IF on a switch.
- Find max bed size improved.
- Advanced settings tick box.
- Mark material corners with M.
- "Min. travel height".

## BUILD 8
- Lead-out right at the end of the cut; run-on goes past it.
- Camera position and zoom remembered.
- Workspace menu (save / open); last job comes back on start.
- Homing in the simulator shows properly.
- Logic: My switches (flags), more machine states, warning screens with
  RUN / STOP, check-settings rule.
- Ignore path / Enable path; groups; break apart; box select.
- Job tab W / H with a padlock.

## BUILD 7
- Trace outline no longer flickers the paths.
- Run-on on closed shapes follows the line round.
- Logic sees inputs while moving.
- Limits always on; home switches are the home-side limits.
- Camera zoom; cut settings remembered between runs.

## BUILD 6
- Camera on the sheet; parts snap to it. Trace with torch, laser or camera.
- Logic rules with machine states and all-of / any-of groups.
- Paths range on the Program card ("1-5, 7, 10").
- Limit switches page.
- Camera settings by right-click; camera can dock left or right.

## BUILD 5
- Left panel: Position, Jog, Torch height, Tools.
- Right-click cards to show / hide parts or use large buttons.
- F1-F12: park position or macro.
- Probe button finds the material under the torch.
- Macro IF / ELSE, Pause, Stop, Warning.
- Logic: input rules and custom warning screens.
- Gamepad axis mapping, jog wheel, webcam with crosshair.

BUILDS 1-4 (first machine runs)
-------------------------------
- New program replacing MyPlasmCNC.exe, using the same controller firmware.
- Side menus no longer covered by the work area.
- Pierce delay and "Before firing" macro timed by PlasmLogic.
- Homing backs off a switch until it opens; Y and A home on their own switches.
- Torch button turns off; OUT1 button with the Plasma Interface.
- Arc out at 0 V counts as arc lost.
- Scriber travel height.
- Homing no longer leaves the controller braking.
- Arc voltage always in the status bar.
- Material detect closed: Z can't go lower.
- Parts rotate and mirror.
- Run-on after each cut.
- THC on the real controller (Plasma Interface, RS485).
