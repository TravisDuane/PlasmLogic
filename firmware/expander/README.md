# I/O expander for PlasmLogic

`expander.ino` turns an Arduino or ESP32 into extra outputs and inputs for PlasmLogic:
tower lights, relays, a buzzer, an air-pressure switch, door switches. Up to 32
outputs and 32 inputs.

## Setting it up

1. Open `expander.ino` in the Arduino IDE. Set `OUT_PINS` and `IN_PINS` at the
   top, and `OUT_ACTIVE_LOW` to match your relay module (most switch on with
   LOW). Upload it.
2. In PlasmLogic: **Settings → Expander**. Tick "Use an I/O expander", pick the board's
   COM port (Device Manager → Ports shows the one that appears when you plug it
   in; not the MyPlasm controller) and Save. The status line should say
   "Connected: Expander … (8 outputs, 4 inputs)".
3. List the same number of outputs and inputs as the sketch, name them and
   pick what each does.

"Simulated (no board)" as the port tries everything without hardware: click
inputs in the I/O card to close them.

## Wiring

- **Inputs:** a switch between the pin and GND. The sketch turns the internal
  pull-ups on, so a closed switch is "on". Tick NC in PlasmLogic for a normally closed
  switch. 12/24 V sensors need an opto-isolator or a divider down to 5 V
  (3.3 V on an ESP32).
- **Outputs:** through a relay module or a transistor/MOSFET board, never a
  lamp, solenoid or coil straight from a pin. Tower lights are often 24 V: run
  each colour through a relay.

The sketch picks the pins for the board you compile it for:

| Board | Outputs (default) | Inputs (default) | Status light |
|---|---|---|---|
| Uno / Nano / Leonardo / Pro Micro | D2–D9 | D10, D11, D12, A0 | LED on D13 |
| ESP32 DevKit (WROOM) | 16, 17, 18, 19, 21, 22, 23, 25 | 26, 27, 32, 33 | LED on GPIO 2 |
| ESP32-C3 Zero / SuperMini | 0, 1, 3, 4, 5, 6 | 7, 20, 21 | WS2812 on GPIO 10 |
| ESP32-S3 Zero / DevKitC | 1, 2, 4, 5, 6, 7, 8, 9 | 10, 11, 12, 13 | WS2812 on GPIO 21 (DevKitC: 48 or 38) |

Never use an ESP32-C3's GPIO 18/19 or an S3's 19/20: they are the USB port,
and driving them kills the connection (Windows then reports "semaphore
timeout", os error 121). On C3 and S3 boards with USB on the chip, set
**Tools → USB CDC On Boot → Enabled** before uploading, or the sketch talks
to the wrong port.

### Status light

| Light | Meaning |
|---|---|
| short dim red blink every 2 s | board running, PlasmLogic not connected |
| slow blue flash | connected to PlasmLogic, machine idle |
| green flash | job running |
| amber, steady | job paused |
| fast red flash | E-STOP |

If red and green come out swapped, set `RGB_SWAP_RG = true`.
`RGB_BRIGHT` sets the brightness.

## What PlasmLogic can do with them

Outputs (each one picks one of these):

- **Manual / macros:** switched by "Expander out" macro steps, gamepad buttons
  or a click in the I/O card. "Off on STOP" switches it off when a job is
  stopped or E-STOP is hit.
- **Job running / Job paused / Not running:** tower lights (green, amber, red).
- **E-STOP**, **Machine moving**, **Homing**, **Torch on**.
- **Air solenoid:** on with a job, off "Air off after" seconds after it.
- **Job finished (3 s):** a buzzer or a flashing light.

Inputs:

- **Show only:** shown in the I/O card. "Wait for input" macro steps can still
  wait for it.
- **Required to cut:** must be on to start or resume a job that fires the
  torch, and a running job pauses when it goes off (air pressure, a door, water
  level). If the board stops answering, it counts as off.
- **Start, Pause, Start/pause, STOP, Plasma or Scribe while held, a macro:**
  like the controller's general inputs.

Macro steps (Settings → I/O & macros):

- **Expander out:** output on or off.
- **Wait for input:** waits until an input is on or off, for at most a set
  time. After that the job pauses, and Resume waits again.

In a job on the real controller the machine comes to a stop at these steps:
PlasmLogic switches the expander itself, then lets the controller carry on. They sit
naturally at pierces and cut ends (before / after firing, after each cut,
scribe and finish macros).

## Timing and safety

The board is switched by the PC over USB, so it is a few milliseconds behind,
not locked to the motion like the controller's own OUT1/OUT2. Keep the torch on
the controller. The board switches every output off when it has not heard
from PlasmLogic for 1.5 s. PlasmLogic treats a board that has been silent for 2 s as lost:
inputs read as off, so "Required" inputs pause the job. **E-STOP must stay
hard-wired:** don't build it on the expander.

## Protocol

Text lines, 115200 baud by default, ending with `\n`:

| Direction | Line | Meaning |
|---|---|---|
| PlasmLogic → board | `?` | who are you |
| PlasmLogic → board | `S<hex>` | set all outputs, bit 0 = output 1 (sent on change and at least every 250 ms) |
| PlasmLogic → board | `M<n>` | machine state for the status light, sent with every `S`: 0 idle, 1 running, 2 paused, 3 E-STOP |
| board → PlasmLogic | `MPX <outputs> <inputs> <name>` | answer to `?`, and at start-up (`BOARD_NAME`) |
| board → PlasmLogic | `FW <firmware> (<chip>)` | right after `MPX` (`FIRMWARE` in the sketch; PlasmLogic shows it) |
| board → PlasmLogic | `BD <board>` | after `FW`: the board picked in the Arduino IDE (`ARDUINO_BOARD`); left out when the IDE gives none |
| board → PlasmLogic | `I<hex>` | inputs, bit 0 = input 1, 1 = on (sent on change and at least every 250 ms) |

Any board that speaks this works: Teensy, Raspberry Pi Pico, or a PLC with a
serial port.
