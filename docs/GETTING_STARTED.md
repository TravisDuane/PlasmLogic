# Getting started

How to set up PlasmLogic and cut the first part. Test on scrap first and keep a
hand on E-STOP the whole time.

## 1. Install

1. Download the latest zip from [Releases](https://github.com/TravisDuane/PlasmLogic/releases/latest).
2. Unzip it anywhere, e.g. `C:\PlasmLogic`.
3. Close MyPlasm. Only one program can talk to the controller at a time.
4. Plug in the controller and run `PlasmLogic.exe`.

Needs Windows 10/11 64-bit and the FTDI driver. If MyPlasm works on the PC,
the driver is already there.

Settings are saved in `%APPDATA%\PlasmLogic`. To update, replace
`PlasmLogic.exe` only; settings stay.

## 2. First run

![First-run setup](screenshots/first-run-setup.png)

A short setup asks for units, bed size, homing switches and the home corner.
Everything can be changed later in Settings.

If MyPlasm is installed, its materials (`store\par_*`) are copied across and
the setup window says how many.

With no controller plugged in it runs in simulation (amber SIMULATION tag).
Everything works on screen, nothing moves.

## 3. The main window

![Main window](screenshots/main-window.png)

| Part | What it does |
|---|---|
| Toolbar | Open a file, Workspace (save / open), Settings, Log, Connect |
| Position | X Y Z, head point (torch, laser, scribe, marker), Home buttons |
| Jog | Jog buttons, step size, jog speed |
| Torch height | Torch picture, Z, Material Z, Probe, THC |
| Sheet | The bed and the job. Drag parts, right-click for more |
| Program | START, PAUSE, STOP, time, path counter |
| Material | Cut speed, heights, pierce delay. Save as a preset |
| Job / Cut path / Layers | Parts, scale, rotate, snap, lead-ins, kerf, layers |
| Status bar | Link, torch, outputs, arc voltage, homed, feed |

Hover over anything to see what it does.

Cards can be moved and new button cards added: Settings > Software > Edit layout.

## 4. Settings to check first

Settings > tick **Advanced settings** on the Software tab to see every tab.

- **Electronics:** steps per mm (travel per motor rev), motor directions,
  inputs NC / NO, limit switches, Plasma Interface.
- **Machine:** bed size, speeds, acceleration, homing, soft limits.
- **Functions:** material sensing (ohmic or floating head), heads.
- **Software:** "Allow motion and outputs on the real controller". Off = you can
  connect and watch inputs, but nothing moves.

Check distances: step-jog X 200 mm and measure. If it's off, change the travel
per motor rev.

## 5. Homing

Click **All** in the Position card (or Z, X, Y, XY).

- Z goes to the top first, then X and Y to the home corner.
- Each axis touches its switch fast, backs off, touches again slowly.
- With two Y motors, each stops at its own switch. That squares the gantry.
- If a switch never closes, homing stops with an error.
- If the controller doesn't carry out a move (sitting right on the switch at
  power-up), it backs away another 10 mm and tries that axis again, twice at
  most. Settings > Machine > Homing > If a move fails, back away.
- If homing doesn't start, a popup says why.
- Set work X / Y 0 after homing: tick it in Settings > Machine > Homing, or
  right-click the Position card.

Until an axis is homed it only jogs at safety speed.

## 6. Jogging

| Key | Does |
|---|---|
| Arrow keys | X / Y |
| Page Up / Page Down | Z (and Z nudge while cutting) |
| Esc | STOP |

- Hold two keys for a diagonal.
- Step: Cont. or 0.1 / 1 / 10 / 100 mm per press.
- Right-click the Jog card > Torch button in the middle, to fire the torch from
  the jog buttons.
- Z nudge while cutting: how far Z+ / Z- move the torch while a job runs.

Right-click a position in the Position card:

- **Go to...**: type a work X, Y and / or Z. XY moves at travel height. It
  won't go outside the soft limits, or on an axis that isn't homed.
- **Set work X / Y 0 after homing**.
- **Show inch / Show mm**.
- Gamepad and jog wheel: Settings > Controllers.
- Keys can be changed: Settings > Controllers > Keyboard.

## 7. Materials

The Material card holds cut speed, small parts speed, cut height, pierce
height, pierce delay and travel height. Pick a preset or change the numbers
and **save as...**.

## 8. Loading a job

**Open** a DXF, PLT, TAP/NC or .2d file. More files add more parts.

- Drag a part to move it. Right-click for rotate, mirror, group, layer.
- Job tab: scale, width / height, rotate, mirror, snap to the torch / laser /
  camera with the 9-point reference.
- Cut path tab: lead-in, lead-out, kerf offset, direction, small holes.
- Mark material corners with **M** (torch, laser or camera point). Right-click
  the sheet > Nest parts in it.
- Lines the head can't reach show red.

**Trace outline** runs round the job with the torch off. Check it's on the sheet.

## 9. Material height

Jog the torch over the plate, a little above it, and press **Probe** in the
Torch height card. Z comes down slowly until it touches, sets that as work Z 0,
then lifts to travel height.

To check the floating head correction: Settings > Functions > under Floating
head switch, **Test**. It probes, then comes up the height set next to it
(10 mm). Measure the gap. If it's off, change the correction by the difference,
Save and test again.

## 10. Cutting

1. Press **START**.
2. The first job after power-on shows "Check the settings". RUN carries on,
   STOP stops.
3. Each pierce: probe, fire, wait for the arc, pierce delay, down to cut height.
4. Done paths fill in on the sheet.

![Cutting](screenshots/cutting.png)

- **PAUSE** stops the torch and motion. **RESUME** asks: from here, or start the
  path again.
- **STOP** or Esc stops everything and turns the torch and job outputs off.
- Arc lost: the job pauses, or restarts the cut if ARC auto restart is on.

## 11. THC (beta)

Needs the Plasma Interface (Settings > Electronics).

- Tick **THC (beta)** in the Torch height card.
- Target 0 V = take the voltage from the next cut once the arc settles.
- Pick the voltage divider your cutter uses (1:1 RAW, 20:1, 50:1).
- Watch the first cuts. Keep a hand on STOP.

## 12. Height map (beta)

Off until ticked: Settings > Functions > Height map (beta) > Use the height map.

![Height map](screenshots/height-map-job.png)

It touches the plate on a grid and the torch follows that shape while cutting.
It doesn't allow for the metal warping while it's cut, so you may need to step
Z by hand (Page Up / Page Down) to keep the cut height. THC on turns it off.

Area: **Job** puts one grid over the whole job. **Each part** puts a grid on
every part, so the gaps between parts aren't probed.

![Height map on each part](screenshots/height-map-parts.png)

## 13. Macros, Logic and F-keys

- **Macros** (Settings > I/O & macros): buttons that switch outputs, wait,
  set flags, move and home (Z, X, Y, XY or all). A macro waits for homing to
  finish before its next step. Also run before firing the torch, after each
  cut and at the end of a job.
- **Logic** (Settings > Logic): all conditions live here. E.g. air pressure
  input off: don't start, pause the job and show a warning screen.
- **F-keys**: F1-F12 as park positions or macros.

![Logic](screenshots/settings-logic.png)

## 14. I/O expander

An Arduino or ESP32 on USB adds up to 32 outputs and 32 inputs: tower lights,
relays, buzzer, air switch. Upload `firmware/expander/expander.ino`, then
Settings > Expander. See [the expander README](../firmware/expander/README.md).

## 15. Troubleshooting

| Problem | Fix |
|---|---|
| Controller in use by MyPlasmCNC.exe | Close MyPlasm, click Connect |
| USB device not found | Check the cable, power and FTDI driver |
| Controller locked | Click Unlock in the status bar |
| E-STOP stays on after a power cut | Wait for "Controller restarted", or Disconnect / Connect. With the controller off, the simulation isn't locked |
| Positions wrong | Home again |
| Homing doesn't start | Read the popup: still stopping, E-STOP, inputs not read yet |
| Job won't start | Read the message: expander, height map, a Logic rule, or a path out of reach |
| Probe won't start | The probe input is already closed: check the torch isn't touching |
| Arc goes out | Consumables, air, earth clamp, then resume |

Each session writes a log to `%APPDATA%\PlasmLogic\logs` (Settings > Software
> Debug > Open log folder). Send the newest one with any fault report.
