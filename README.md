# PlasmLogic

Control software for plasma tables that run the **MyPlasm CNC** controller. It
replaces MyPlasmCNC.exe and talks to the controller's stock firmware (1.2.49)
over USB. Nothing on the controller needs changing.

Free and open source. Use it, change it, share it.

Not made by or connected with the makers of MyPlasm. MyPlasm is only named so
you know which controller this works with.

[![Buy me a coffee](https://img.shields.io/badge/Buy_me_a_coffee-support_PlasmLogic-ffb000?style=for-the-badge&logo=buymeacoffee&logoColor=black&labelColor=1b1b1b)](https://buymeacoffee.com/travisduane)

![Main window](docs/screenshots/main-window.png)

## Download

Get the latest zip from **[Releases](https://github.com/TravisDuane/PlasmLogic/releases/latest)**, unzip it anywhere
and run `PlasmLogic.exe`. Older builds are in the releases too.

Needs Windows 10/11 64-bit and the FTDI driver. If MyPlasm works on the PC, the
driver is already there.

New to it? Read **[Getting started](docs/GETTING_STARTED.md)**.

## Status

Used on my own table. Test everything on scrap first and keep a hand on E-STOP.

- **Beta:** THC, height map, jog wheel, THC run by the controller.
- Known problems and what isn't mapped yet: [PROTOCOL.md, section 12](docs/PROTOCOL.md#12-not-working-or-not-mapped-yet).

## Features

**Controller**
- Stock MyPlasm controller, stock firmware, no flashing.
- Simulation with no controller plugged in: jobs, probing, homing, inputs, THC.
- Reconnects by itself after a power cut. Position kept through a restart or power cut.
- Status bar: link, torch, outputs, arc voltage, limit switches, homed, feed, queue.

**Homing and limits**
- Home all axes or one at a time. Two Y motors square the gantry.
- Soft limits, safety margin, limit switches at both ends, lowest Z (top of slats).
- Homing stops with an error if a switch never closes.
- Find max bed size.

**Jogging**
- Smooth jog with keys, gamepad or jog wheel. Diagonals without stopping.
- Step jog 0.1 / 1 / 10 / 100 mm. Keys can be changed.

**Files and layout**
- DXF, PLT/HPGL, G-code (TAP/NC/NGC) and MyMiniCAD .2d.
- Several parts per job. Move, rotate, mirror, scale, group, break apart, undo.
- Snap to the torch, laser or camera. Mark material corners with M.
- Mark an off-cut outline and nest parts into it.
- Layers: plasma, scribe, marker, off. Ignore single paths, cut a range of paths.

**Cut path**
- Lead-in / lead-out, kerf offset, cut direction, run-on, corner slow-down.
- Small holes cut, scribed or pecked (round holes only if you like).

**Cutting**
- Material presets. MyPlasm's materials are copied in on the first run.
- Probe before each pierce (ohmic, floating head or external probe).
- Pause, resume from here or from the start of the path. Z nudge mid-cut.
- ARC auto restart. Trace outline and trace paths (torch off).
- THC from the Plasma Interface arc voltage (beta).
- Height map (beta, off until turned on in Settings).

**Heads**
- Torch, laser pointer, scriber, marker and camera, each with its own offset and reach shown on the bed.

**Macros and Logic**
- Macros: outputs, waits, flags, moves, homing (Z, X, Y, XY or all).
- Logic rules on inputs, outputs, flags and machine state, with warning screens.
- F1-F12 park positions or macros. Your own button cards.

**I/O expander**
- An Arduino or ESP32 on USB for up to 32 more outputs and 32 inputs: tower lights, relays, air switch.
- Sketch in [firmware/expander](firmware/expander).

**Other**
- Simple and advanced settings, optional password for advanced.
- Themes. Debug window. Log file every session.

## A look around

### Main window

![Main window](docs/screenshots/main-window.png)

Position and jog on the left, the sheet in the middle, program, material and
job on the right. Every side card can be moved, swapped to the other side or
taken off (Settings > Software > Edit layout). The sheet shows the bed, where
each head can reach, the cut order, lead-ins and the torch, laser and scribe
crosses where they are now.

### Jog

![Jog](docs/screenshots/jog.png)

Hold a button (or arrow keys / Page Up / Page Down) for a smooth jog, or pick a
step of 0.1 / 1 / 10 / 100 mm. Diagonals run without stopping. Until the
machine is homed it only jogs at the safety speed, shown in amber underneath.
Z nudge while cutting is how far Z+ / Z- move the torch during a job.
Right-click the card for a Torch button in the middle.

### Torch height

![Torch height card](docs/screenshots/torch-height-card.png)

A live picture of the torch over the plate: travel, pierce and cut heights,
the arc when it's on, and where the plate was found. Probe from here.

### Safe work area and head reach

![Safe work area](docs/screenshots/safe-work-area.png)

The laser, scribe and marker sit off to the side of the torch, so each one
reaches a slightly different part of the bed. The green box is where every
head can reach. The dashed lines are each head's own reach. A path a head
can't get to shows red, and START asks before cutting it.

### Head offsets

![Calibrate the laser](docs/screenshots/calibrate-head-offset.png)

Right-click Laser, Scribe or Marker in the Position card to calibrate it: put
the torch on a mark, then the head on the same mark, and it works out the
offset. Pick a head as the Head point and the readout, Zero and Go to all use
that point.

### Custom buttons

![Custom buttons](docs/screenshots/custom-buttons.png)
![Custom buttons editor](docs/screenshots/custom-buttons-edit.png)

Make your own cards of buttons: outputs, expander outputs, flags, macros or
F-keys. Choose how many per row and how tall. A button that switches something
lights up while it's on.

### Parts: break apart

![Break apart](docs/screenshots/break-apart.png)
![Broken apart](docs/screenshots/broken-apart.png)

Right-click a part > Break apart. Into shapes: each outline with its holes
becomes its own part. Every path on its own: each line is a part. Then move,
turn or nest them one by one.

### Layers: put paths on their own layer

![New layer](docs/screenshots/path-to-new-layer.png)

Right-click a path > Layer > New layer, for this path or the whole part. A
layer can be plasma, scribe, marker or off, so you can engrave with the
scriber, mark with a pen or leave lines uncut.

### Small holes: cut, scribe or peck

![Scribe all small holes](docs/screenshots/scribe-all-holes.png)
![Scribe only round holes](docs/screenshots/scribe-round-holes.png)

Cut path tab > Holes up to. Holes that size or smaller can be cut as normal,
scribed (a + and the circle, to drill later) or pecked (one pierce in the
middle). Round holes only: true circles get scribed or pecked, slots and other
shapes are still cut. Top: every small hole scribed. Bottom: only the round
ones, the slot is cut.

### Material outline and nesting

![Material outline](docs/screenshots/material-outline.png)
![Nest options](docs/screenshots/nest-options.png)
![Nested](docs/screenshots/nested.png)

Move a head to each corner of an off-cut and press M. The outline can have any
number of corners. Right-click the sheet > Nest parts in it: pick the corner
to pack into, turn steps, gap and edge margin. It goes by the real lines and
lead-ins and keeps inside the outline and in reach of every head. Parts that
don't fit go on a "Not nested" layer. Ctrl+Z undoes it.

### Height map (beta)

![Height map over the job](docs/screenshots/height-map-job.png)
![Height map on each part](docs/screenshots/height-map-parts.png)

Touches the plate on a grid and the torch follows that shape while it cuts.
Over the whole job, or a grid on each part (small parts get fewer points).
The colours show high and low spots. Off until ticked in Settings > Functions.
It doesn't allow for the metal warping while it's cut, so you may still need
to step Z by hand.

### THC (beta)

![THC run by](docs/screenshots/thc-run-by.png)

Uses the arc voltage from the Plasma Interface. Run by the software (the
default) or by the controller. High speed THC makes it correct faster.
Target 0 V takes the voltage from each cut once the arc settles.

### Macros and hooks

![Macro hooks](docs/screenshots/macro-hooks.png)

Macros are lists of simple steps: Z up / to / top, wait, outputs, move, go to,
expander outputs, flags, show a warning, pause, stop and home. Run them from a
button, an F-key or a Logic rule. The same steps also run at set points of a
job: before firing the torch, after each cut, when the job is finished, and
the same for the scriber and marker.

### Logic rules

![Logic rules](docs/screenshots/logic-rules.png)
![Rule: not homed](docs/screenshots/logic-not-homed.png)

All the "if this then that" lives here. WHEN inputs, outputs, flags or machine
states (idle, moving, job running, cutting, paused, job starting, first job
since power on, homed...) are all / any / not all / none true, THEN don't
start, pause, stop, show a warning or a RUN / STOP question, switch an output,
run a macro or set a flag. Rules can sit inside rules, and a hold time stops a
flickering switch setting one off. Examples above: check the settings before
the first job, and stop with a warning if a job starts when not homed.

### Warning screens

![Warning screen options](docs/screenshots/warning-screen-options.png)

| | |
|---|---|
| ![Blue](docs/screenshots/warning-blue.png) | ![Amber](docs/screenshots/warning-amber.png) |
| Blue (info) | Amber (warning) |
| ![Red](docs/screenshots/warning-red.png) | ![Red RUN / STOP](docs/screenshots/warning-red-run-stop.png) |
| Red (danger) | Red with RUN / STOP |

Make your own: title, message, colour, OK or RUN / STOP, show the material,
beep, close by itself after a few seconds. RUN / STOP screens pause a running
job until you answer. Shown by Logic rules and macros.

![Check the settings](docs/screenshots/warning-check-settings.png)

The one that comes with it: before the first cut after power on, it shows the
material, speeds and heights and asks RUN or STOP.

### I/O expander

![Expander outputs and inputs](docs/screenshots/expander-outputs-inputs.png)

An Arduino or ESP32 on a USB serial port adds up to 32 outputs and 32 inputs.
Name each one. Outputs can follow the machine (torch on, job running, job
paused, stopped...) or be switched by buttons, macros and rules. Inputs can be
shown only, or used in Logic. "Needed for jobs" won't start a job while the
expander isn't connected.

### Settings

| | |
|---|---|
| ![Machine](docs/screenshots/settings-machine.png) | ![Electronics](docs/screenshots/settings-electronics.png) |
| Machine: bed, speeds, homing, limits | Electronics: steps, motors, inputs, Plasma Interface, THC |
| ![Functions](docs/screenshots/settings-functions.png) | ![I/O and macros](docs/screenshots/settings-io-macros.png) |
| Functions: height sensing, heads, park, height map | I/O & macros |
| ![Logic](docs/screenshots/settings-logic.png) | ![F-keys](docs/screenshots/settings-fkeys.png) |
| Logic: rules, flags, warning screens | F-keys: park positions or macros |
| ![Controllers](docs/screenshots/settings-controllers.png) | ![Camera](docs/screenshots/settings-camera.png) |
| Controllers: keyboard, gamepad, jog wheel | Camera |
| ![Expander](docs/screenshots/settings-expander.png) | ![Software](docs/screenshots/settings-software.png) |
| Expander | Software: motion lock, layout, password, debug |
| ![Debug](docs/screenshots/debug-window.png) | ![First run](docs/screenshots/first-run-setup.png) |
| Debug window: raw inputs, outputs, counters | First-run setup |

## Docs

- [Getting started](docs/GETTING_STARTED.md): install, first run, homing, cutting.
- [USB protocol and how the controller works](docs/PROTOCOL.md): every command mapped, what isn't, and known problems.
- [Change log](CHANGELOG.md)
- [I/O expander](firmware/expander/README.md)
- [docs/dev](docs/dev): build notes, defaults and the to-do list.

## Building from source

Written in Rust (egui for the window).

1. Install Rust with [rustup](https://rustup.rs), GNU toolchain (`stable-x86_64-pc-windows-gnu`).
2. In the project folder:

```
cargo test --workspace
cargo build --release -p mp-app
```

The exe is `target\release\plasmlogic.exe`.

Run in simulation with no controller: set `PLASMLOGIC_OFFLINE=1` first.

| Folder | What's in it |
|---|---|
| `crates/mp-core` | geometry, settings, materials, cut paths, height map |
| `crates/mp-import` | DXF, PLT, G-code and .2d import |
| `crates/mp-device` | FTDI link, 24-byte frames, controller commands, motion planning |
| `crates/mp-app` | the program: window, machine thread, simulator, command line tools |
| `firmware/expander` | Arduino / ESP32 sketch for the I/O expander |
| `tools/ftd2xx-shim` | logging `ftd2xx.dll` used to capture what MyPlasm sends |
| `patches` | two small crate patches for the Windows GNU build |

## Support

PlasmLogic is free and always will be. If it saves you time on the table
and you want to say thanks, you can buy me a coffee.

<a href="https://buymeacoffee.com/travisduane"><img src="https://img.buymeacoffee.com/button-api/?text=Buy%20me%20a%20coffee&emoji=&slug=travisduane&button_colour=FFDD00&font_colour=000000&font_family=Cookie&outline_colour=000000&coffee_colour=ffffff" alt="Buy me a coffee" height="50"></a>

Or scan:

<a href="https://buymeacoffee.com/travisduane"><img src="docs/support/buymeacoffee-qr.webp" alt="Buy me a coffee QR code" width="160"></a>

## License

MIT. See [LICENSE](LICENSE).
