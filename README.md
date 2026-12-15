# PlasmLogic

Control software for plasma tables that run the **MyPlasm CNC** controller. It
replaces MyPlasmCNC.exe and talks to the controller's stock firmware (1.2.49)
over USB. Nothing on the controller needs changing.

Free and open source. Use it, change it, share it.

Not made by or connected with the makers of MyPlasm. MyPlasm is only named so
you know which controller this works with.

![Main window](docs/screenshots/cutting.png)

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
- Several parts per job. Move, rotate, mirror, scale, group, undo.
- Snap to the torch, laser or camera. Mark material corners with M.
- Nesting in the material.
- Layers: plasma, scribe, marker, off. Ignore single paths, cut a range of paths.

**Cut path**
- Lead-in / lead-out, kerf offset, cut direction, run-on, small holes, corner slow-down.

**Cutting**
- Material presets. MyPlasm's materials are copied in on the first run.
- Probe before each pierce (ohmic, floating head or external probe).
- Pause, resume from here or from the start of the path. Z nudge mid-cut.
- ARC auto restart. Trace outline and trace paths (torch off).
- THC from the Plasma Interface arc voltage (beta).
- Height map (beta, off until turned on in Settings).

**Heads**
- Torch, laser pointer, scriber, marker and camera, each with its own offset.

**Macros and Logic**
- Macros: outputs, waits, flags, moves.
- Logic rules on inputs, outputs, flags and machine state, with warning screens.
- F1-F12 park positions or macros. Your own button cards.

**I/O expander**
- An Arduino or ESP32 on USB for up to 32 more outputs and 32 inputs: tower lights, relays, air switch.
- Sketch in [firmware/expander](firmware/expander).

**Other**
- Simple and advanced settings, optional password for advanced.
- Themes. Debug window. Log file every session.

## Screenshots

| | |
|---|---|
| ![Main window](docs/screenshots/main-window.png) | ![Check the settings](docs/screenshots/warning-screen.png) |
| Main window | Warning screen before the first job |
| ![Machine](docs/screenshots/settings-machine.png) | ![Electronics](docs/screenshots/settings-electronics.png) |
| Settings: Machine | Settings: Electronics |
| ![Functions](docs/screenshots/settings-functions.png) | ![I/O and macros](docs/screenshots/settings-io-macros.png) |
| Settings: Functions | Settings: I/O & macros |
| ![Logic](docs/screenshots/settings-logic.png) | ![F-keys](docs/screenshots/settings-fkeys.png) |
| Settings: Logic | Settings: F-keys |
| ![Controllers](docs/screenshots/settings-controllers.png) | ![Camera](docs/screenshots/settings-camera.png) |
| Settings: Controllers | Settings: Camera |
| ![Expander](docs/screenshots/settings-expander.png) | ![Software](docs/screenshots/settings-software.png) |
| Settings: Expander | Settings: Software |
| ![Height map](docs/screenshots/height-map.png) | ![Debug](docs/screenshots/debug-window.png) |
| Height map (beta) | Debug window |
| ![First run](docs/screenshots/first-run-setup.png) | |
| First-run setup | |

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

## License

MIT. See [LICENSE](LICENSE).
