# MyPlasm controller: USB protocol and how it works

Everything known about the stock MyPlasm CNC controller and how PlasmLogic
talks to it: the USB/FTDI layer, the 24-byte frame, every command, the flags
word, how motion behaves in the firmware, the RS485 Plasma Interface, and the
traps found on the bench and on the machine.

How it was found: the MyPlasm program and the controller firmware were read in
Ghidra, then checked on the real controller (firmware 1.2.49, Dec 2026), then a
logging `ftd2xx.dll` (`tools/ftd2xx-shim`) captured what MyPlasm actually sends.
Nothing here comes from the makers of MyPlasm. Use it at your own risk.

What isn't working or isn't mapped yet: [section 12](#12-not-working-or-not-mapped-yet).

Tags used below:

| Tag | Meaning |
|---|---|
| **[BENCH]** | measured on the real controller |
| **[MACHINE]** | seen on the real machine with motors |
| **[FW]** | read from the firmware disassembly |
| **[HOST]** | read from the original PC program |
| **[BOTH]** | firmware and host agree |
| **[GUESS]** | inferred, not checked |

---

## 1. Hardware

| Part | What it is |
|---|---|
| MCU | STM32F103 (high density), 72 MHz. Firmware is a raw 16.5 KB binary (`MyPlasmCNC.pfw`), not encrypted, loads at `0x08000000` (SP `0x2000E888`, reset `0x080001ED`). [FW] |
| USB | FTDI FT232R-class USB-UART bridge. USB description string **`"MyPlasm CNC"`**. [HOST][BENCH] |
| PC link | STM32 **USART1** (`0x40013800`) to the FTDI chip. [FW] |
| Plasma Interface | STM32 **USART2** (`0x40004400`), RS485 half duplex, PA1 drives the transceiver's DE pin. [FW] |
| Step timers | TIM1 makes the step pulses (speed index → prescaler). TIM3 runs the firmware's own THC. TIM2 resynchronises the receiver. [FW] |
| Step/dir pins | Counter 0 = X, 1 = Y, 2 = Z, 3 = A. Firmware GPIO bits: X step 14 / dir 15, Y 6 / 7, Z 8 / 9, A ? / 13 (port not resolved). Checked on the board's PUL/DIR LEDs. [BENCH] |
| Outputs | OUT1 = GPIO "pin 11", OUT2 = "pin 10". MyPlasm used OUT1 as the torch. [FW] |
| Inputs | 8 inputs: GPIOC 0,1,2,3,5 then GPIOB 0,1,2. Read in SysTick only after a parameter set has been loaded. [FW][BENCH] |
| Firmware update | The host toggles FTDI CBUS pins (`FT_SetBitMode`) to drive BOOT0/NRST and flashes through the STM32 ROM UART bootloader (ST AN3155, Intel HEX). The stock firmware can always be put back with standard ST tools. [HOST][GUESS] |

Input order (bit = input number, also PlasmLogic's `INPUT_NAMES`) [BENCH]:

| Bit | Input |
|---|---|
| 0 | Home X |
| 1 | Home Y |
| 2 | Home Z |
| 3 | E-STOP |
| 4 | Material detect (ohmic / floating head) |
| 5 | Collision |
| 6 | General input 1 (MyPlasm: firmware wait state `0x67`) |
| 7 | General input 2 (MyPlasm: ARC OK, wait state `0x68`) |

---

## 2. The FTDI layer

### 2.1 Driver

* The original program and PlasmLogic both use FTDI's **D2XX** API (`ftd2xx.dll`), not a
  virtual COM port.
* PlasmLogic loads the DLL at run time (`LoadLibraryW` + `GetProcAddress`, see
  `crates/mp-device/src/transport.rs`). It builds and runs in simulation on a PC
  with no FTDI driver at all.
* **A 64-bit program needs the 64-bit DLL** (`C:\Windows\System32\ftd2xx.dll`,
  installed by FTDI's CDM driver package in `MyPlasmCNC\drivers`). The 32-bit
  copy that ships next to `MyPlasmCNC.exe` will not load into a 64-bit process.

D2XX functions used:

| Function | PlasmLogic use |
|---|---|
| `FT_ListDevices` | count devices (`FT_LIST_NUMBER_ONLY`), and read each description (`FT_LIST_BY_INDEX \| FT_OPEN_BY_DESCRIPTION`; the first argument is then the index itself, not a pointer) |
| `FT_OpenEx` | open by description `"MyPlasm CNC"` (`FT_OPEN_BY_DESCRIPTION` = 2) |
| `FT_SetBaudRate` | 921 600 |
| `FT_SetDataCharacteristics` | 8 bits, **2 stop bits**, no parity |
| `FT_SetFlowControl` | none |
| `FT_SetLatencyTimer` | **2 ms** (the default 16 ms makes every transaction slow) |
| `FT_SetTimeouts` | read 5 ms, write 100 ms |
| `FT_Purge` | RX+TX (3) before every attempt, so a stale reply can't be taken for the new one |
| `FT_GetQueueStatus` | poll until 24 bytes are waiting (sleep 200 µs between polls) |
| `FT_Read` / `FT_Write` | 24-byte frames |
| `FT_Close` | on drop |

The original program also imports `FT_SetBitMode` (bootloader) and
`FT_GetQueueStatus`.

### 2.2 Serial settings

| Setting | Value | Source |
|---|---|---|
| Baud | **921 600** (STM32 `BRR = 0x4E` at 72 MHz → 923 077 actual, 0.16 % off, fine) | [FW][BENCH] |
| Format | **8N2**: 8 data bits, no parity, **2 stop bits** | [FW][BENCH] |
| Flow control | none | [HOST] |
| Receive | DMA1 channel 5 into a 24-byte buffer. A TIM2 timeout re-arms the DMA, so a broken frame is dropped and the next one lines up. | [FW] |

### 2.3 "Busy" vs "not found"

Only one program can hold the FTDI device.

* If `FT_OpenEx` fails but `FT_ListDevices` still counts a device, the
  controller is plugged in but open in another program (usually
  `MyPlasmCNC.exe`). PlasmLogic reports "in use by another program".
* If no device is counted, it says "USB device not found".
* PlasmLogic retries every 3 s while idle with auto-connect on, so closing MyPlasm
  lets PlasmLogic connect by itself.

---

## 3. The frame (24 bytes, both directions) [BOTH][BENCH]

| Offset | Request (PC → controller) | Reply (controller → PC) |
|---|---|---|
| `0x00–0x03` | `p0` (i32, little-endian) | `s0` |
| `0x04–0x07` | `p1` | `s1` |
| `0x08–0x0B` | `p2` | `s2` |
| `0x0C–0x0F` | `p3` | `s3` |
| `0x10–0x13` | `p4` | `s4` |
| `0x14` | **command byte** | 0 |
| `0x15` | must be **`0x01`** (the firmware rejects anything else) | `0x00` OK, `0xFF` = bad checksum / format |
| `0x16` | **sequence number** | **event code** (latched, cleared once sent) |
| `0x17` | checksum | checksum |

**Checksum** = `0x55 + sum of bytes 0x00..=0x16`, wrapping 8-bit (`0x55` is `'U'`).

### 3.1 Worked examples

Poll (`0xC9`), sequence 1. Bytes 0x00–0x13 are all 0:

```
00 00 00 00  00 00 00 00  00 00 00 00  00 00 00 00  00 00 00 00  C9 01 01 20
checksum: 0x55 + 0xC9 + 0x01 + 0x01 = 0x120 → 0x20
```

Move X to step 8399 (= 100 mm at 3200 steps / 38.1 mm) at speed index 200,
sequence 5:

```
CF 20 00 00  00 00 00 00  00 00 00 00  00 00 00 00  C8 00 00 00  1E 01 05 30
p0 = 8399 = 0x20CF, p1..p3 = 0, p4 = 200 = 0xC8, cmd 0x1E
checksum: 0x55+0xCF+0x20+0xC8+0x1E+0x01+0x05 = 0x230 → 0x30
```

### 3.2 Transactions and retries [BOTH]

* Strictly one request, one 24-byte reply. Nothing is sent unasked.
* Each new command gets a new sequence number (PlasmLogic: `seq = seq + 1`, wrapping).
* On a timeout, short read, bad checksum or a `0xFF` reply, the **same frame
  with the same sequence number** is sent again.
  * PlasmLogic: up to 16 attempts, sleeping `2·n` ms, purging RX/TX first, 50 ms reply
    timeout each.
  * The original program does the same.
* **The firmware does not execute a command twice when its sequence number
  equals the previous one**, but it still replies. This is what makes retries
  safe for queued moves. [FW][BENCH]
* PlasmLogic keeps link counters (transactions, retries, failures, most retries in
  one): the data behind MyPlasm's "USB Interferences OK / Medium / High"
  gauge. They are shown in the status bar.
* A typical round trip is **~2–3 ms** with a 2 ms latency timer. That is why
  PlasmLogic streams at most 20 ms per worker tick (`STREAM_BUDGET`).

### 3.3 Reply contents

* **Most commands** (moves, poll, resume…):
  * `s0..s3` = step counters of X, Y, Z, A
  * `s4` = entries in the motion queue (0–2400)
* **`0xFD`**: `s0, s1, s2` = firmware version (`1, 2, 49` → "1.2.49").
* **`0xFE`** (diagnostics):
  * `s0` = arc voltage (RS485, calibrated; 999 = over range)
  * `s1` = second RS485 value (9999 = none)
  * `s2` = flags word (section 5)
* **Event byte** (`0x16`): values 1 and 3 send the original program into its
  alarm handling. [HOST] Other values aren't decoded. PlasmLogic shows it but doesn't
  act on it.

---

## 4. Commands

Two classes, and the difference matters a lot:

* **Queued** (`0x01–0x18`, `0x1E`, `0x1F`, `100`) go into a **2400-entry ring
  buffer**. The stepper timer (TIM1) runs them in order.
  * They are **silently dropped while the controller is stopped or braking**
    (flags `0x30000`).
  * The host treats > 2320 entries as "Rx Buff: Full" and waits.
* **Immediate** (`0xC8–0xD7`, `0xFD`, `0xFE`) act the moment they arrive,
  whatever is still in the queue.

### 4.1 Queued commands

| Cmd | Params | Meaning | Conf. |
|---|---|---|---|
| **`0x1E`** | `p0..p3` absolute targets in steps (X, Y, Z, A); `p4` low 16 bits = **speed index 0–380** | 4-axis straight move (Bresenham). The dominant axis runs at the index's rate (section 6). | [BENCH] |
| `0x1F` | `p1`, `p3`, `p4` | Y + A move (only axes 1 and 3 loaded). MyPlasm uses it for rotary jobs (section 13). | [FW][HOST] |
| `0x11` / `0x12` | – | OUT1 on / off (MyPlasm's torch) | [FW] pin, [HOST] order |
| `0x13` / `0x14` | – | OUT2 on / off | [FW] pin, [GUESS] order |
| `0x18` | `p0` = 1 or 2 | wait for general input 1 / 2. MyPlasm waits for ARC OK on input 2. | [BOTH] |
| `0x0A` | `p0` = time | dwell. The host also waits `p0/100 × 95 ms` itself when the send fails. **Not bench-verified: PlasmLogic no longer uses it** (waits are timed on the PC). | [HOST] |
| `0x0E 0x0F 0x10 0x15 0x16 0x17` | `p0`, `p4` = speed | the firmware's homing / limit-switch searches (one per axis / direction). **Not decoded; PlasmLogic homes by itself.** | [FW] |
| `0x01–0x09, 0x0B–0x0D` | various | a jump table not decoded yet (Z moves, ohmic / floating-head probing). **Not used.** | – |
| `0x64` (100) | – | synchronisation marker; the host uses it to wait for the end of motion | [FW] |

Rules for `0x1E` found on the bench:

* **Index > 380 reads past the table** (garbage, ~100 000 steps/s for
  p4 = 500…4000). PlasmLogic clamps to 380.
* **One move must not be too long.** ~42 000 steps work. A 168 000-step jog
  only crawled a few dozen steps. PlasmLogic splits every move into pieces of at most
  **30 000 dominant-axis steps** at the same index (`MAX_SEG_STEPS`); the
  firmware runs straight through equal-speed pieces.
* **DIR is written at the start of every move for every axis.** An axis that
  doesn't move gets "positive" (DIR off). A DIR LED flicking on a still axis is
  expected; the step counters tell whether it really moved.
* Positive move = DIR off, negative = DIR on.

### 4.2 Immediate commands

| Cmd | Params | Meaning | Conf. |
|---|---|---|---|
| `0xC9` | – | does nothing; the reply carries the counters and queue → **status poll** | [FW][BENCH] |
| `0xFD` | – | firmware version | [FW][BENCH] |
| `0xFE` | – | diagnostics (arc V, RS485 value, flags) | [BOTH][BENCH] |
| **`0xCB`** | – | **clear the stop flag and set the run flag**. Send before any motion and after every stop, or queued moves are dropped. | [BOTH][BENCH] |
| `0xCC` | – | clear the stop flag only | [FW] |
| `0xD7` | – | clear the run flag | [FW] |
| **`0xC8`** (200) | `p4` low 16 bits = target index | **controlled stop**. Sets the target speed index (RAM `0x20000010`) and the braking flag `0x20000`. The firmware ramps down at its normal rate, then **flushes the queue and sets "stopped" (`0x10000`)**. Queued commands are ignored until `0xCB`. PlasmLogic sends index 0. | [FW][BENCH] |
| **`0xCF` / `0xD0`** | – | Plasma Interface **start on / off** (flag `0x100`). The RS485 poll then carries 2, which closes the interface's "Plasma start" contacts. **No stop or E-STOP clears it: the host must send `0xD0`.** | [FW][BENCH] |
| `0xD2` / `0xD3` | – | OUT1 set / reset now | [FW][BENCH] |
| `0xD4` / `0xD5` | – | OUT2 set / reset now | [FW][BENCH] |
| **`0xCA`** | `p0 p1 p2 p4` | THC parameters: `p0` target volts (RAM `0x2000002C`), **`p1` arc-voltage scale factor** (`0x2000005C`), `p2` → `0x20000074` (unknown), **`p4` THC rate (`0x20000068`; 0 = firmware THC off, never moves Z)**. PlasmLogic sends `p0 = 0, p1 = factor, p2 = 0, p4 = 0`. | [FW][BENCH] |
| **`0xCD`** | `p0 p1 p2` | **load parameter set** (section 4.3). Sets flag `0x100000`, which turns input sampling on. | [FW][BENCH] |
| `0xCE` | `p0` | set a 32-bit parameter. `p0` → speed index offset `0x20000078`, added to the index in the TIM1 ISR. MyPlasm sends `p0 = 0` on connect; it lasts until power-off. After a power cut it is **not** 0: PlasmLogic (from 19w) sends `0xCE 0` with every `0xCD`. Before that, moves after a power cut ran too fast and stalled. | [FW] |
| `0xD6` | `p2` | set a signed correction value (host sends ±) | [HOST] |
| `0xD1` | – | set an internal value to `0x34` | [FW] |

### 4.3 Parameter set `0xCD` [FW][BENCH]

MyPlasm sends this on connect. **It stays in controller RAM until power-off**,
so whatever MyPlasm last loaded is still active when PlasmLogic connects. PlasmLogic sends its
own on every connect and whenever the RS485 or input-polarity settings change.

| Param | RAM | Meaning |
|---|---|---|
| `p0` | `0x20000020` | config bits:<br>• **`0x20000` = RS485 Plasma Interface on**<br>• `0x10000` = take ARC OK from the RS485 frame<br>• bits 0–3 = four more MyPlasm checkboxes used by the firmware's homing / probing states (not decoded; PlasmLogic sends 0) |
| `p1` | `0x20000038` | a mode value (1 / 2 change the homing / probing states). PlasmLogic sends 0. |
| `p2` | `0x20000028` | **input polarity**: XOR mask applied to inputs 0–7 (MyPlasm's eight per-input NC checkboxes) |

**Trap:** if MyPlasm left `p0` bit `0x20000` set and no interface answers, the
firmware's RS485 watchdog brakes all motion about every 0.75 s. PlasmLogic's own
parameter set on connect fixes it.

### 4.4 Commands PlasmLogic uses

| Purpose | Commands |
|---|---|
| Connect | `FT_OpenEx` → `0xFD` (version) → `0xCD` (params) → `0xCE 0` (speed offset) → `0xCA` (arc scale, firmware THC off) |
| Polling | `0xC9` (counters + queue) every worker tick (8 ms busy / 40 ms idle). `0xFE` every tick while homing, probing or braking; ~30 Hz while moving; ~10 Hz idle. |
| Motion | `0xCB` then `0x1E` pieces, each planned on the PC (section 7). `0x01` XY-only moves when THC is run by the controller. |
| Position | `0x06` sets the counters (Z renumbered from its switch after homing) |
| Stop / pause / jog release | `0xD0` (if Plasma Interface) → `0xD3` (OUT1 off) → marker output off → `0xC8` index 0 |
| Torch | Plasma Interface: `0xCF`/`0xD0` (immediate). Otherwise `0x11`/`0x12` queued in jobs, `0xD2`/`0xD3` from the button. |
| Outputs | `0x11–0x14` queued in jobs; `0xD2–0xD5` from buttons |
| Wait for ARC OK | `0x18 2` (only without the Plasma Interface) |
| Not used | `0x0A` dwell (waits are timed on the PC), `0x0E–0x17` firmware homing, `0x02–0x05`, `0x07`, `0x09`, `0x0B–0x0D`, `0x1F`, `0xD6`, `0xD1`, `0xFF` |
---|---|
| Connect | `FT_OpenEx` → `0xFD` (version) → `0xCD` (params) → `0xCA` (arc scale, firmware THC off) |
| Polling | `0xC9` (counters + queue) every worker tick (8 ms busy / 40 ms idle). `0xFE` every tick while homing, probing or braking; ~30 Hz while moving; ~10 Hz idle. |
| Motion | `0xCB` then `0x1E` pieces, each planned by the host (section 7) |
| Stop / pause / jog release | `0xD0` (if Plasma Interface) → `0xD3` (OUT1 off) → marker output off → `0xC8` index 0 |
| Torch | Plasma Interface: `0xCF`/`0xD0` (immediate). Otherwise `0x11`/`0x12` queued in jobs, `0xD2`/`0xD3` from the button. |
| Outputs | `0x11–0x14` queued in jobs; `0xD2–0xD5` from buttons |
| Not used | `0x0A` dwell, `0x18` wait for input (only without the Plasma Interface, when "Wait for ARC OK" is on), `0x0E–0x17` homing, `0x01–0x0D`, `0x1F`, `0xD6`, `0xD1` (`0xCE 0` is sent with the parameter set) |

---

## 5. Flags word (`0xFE` → `s2`, RAM `0x20000024`) [FW][BENCH]

| Bit | Meaning |
|---|---|
| 0–7 | inputs after the `0xCD p2` XOR. Only updated once `0xCD` has been received. |
| `0x100` | Plasma Interface start on (`0xCF` / `0xD0`) |
| `0x200` | RS485 frame received |
| `0x400` | RS485 link OK (cleared after 15 silent periods) |
| `0x800` | RS485 reply bit 7, only while `0x100` is off and `p0 & 0x10000`: believed **ohmic contact** |
| `0x1000` | **interface arc OK**: `0x100` on and arc voltage 21..199 (with hysteresis) |
| `0x4000` | set when the 0x20000048 countdown runs out (firmware THC delay) |
| `0x10000` | **stopped**: queued commands are dropped. Set when a controlled stop finishes, cleared by `0xCB` / `0xCC`. |
| `0x20000` | **braking**: `0xC8`, or the RS485 watchdog |
| `0x40000` | OUT1 latch |
| `0x80000` | OUT2 latch |
| `0x100000` | parameter set loaded (inputs are live) |
| `0x200000` | run flag (`0xCB` sets, `0xD7` clears) |

PlasmLogic reads the torch state from these latches (`0x100` or `0x40000`), so the
screen follows the queued torch commands of a running job.

---

## 6. Speed: index, table and ramp [FW][BENCH]

* `p4` of `0x1E` is a **speed index**, not mm/min or steps/s. It sets the
  firmware's target index (RAM `0x20000010`).
* The TIM1 update ISR loads the **prescaler** from a 381-entry `u16` table in
  flash at **`0x08003CA4`**, indexed by
  `current index (0x2000000E) + offset (0x20000078, from 0xCE)`.
* **Cruise rate of the dominant axis = `7 200 000 / (table[index] + 1)`
  steps/s** (72 MHz, ARR = 9).
  * Index 0 = 110 steps/s, 50 = 296, 100 = 797, 200 = 5 769, 250 = 15 517,
    380 = 200 000.
  * Measured at indices 50/100/200/250: 296 / 797 / 5 771 / 15 516.
* Each index is ~2 % faster than the one below.
* The full table is in `crates/mp-device/src/speed_table.rs`.
* **Ramp:** the firmware moves its current index toward the target at
  **~470 indices/s**, up and down, also across queued moves.
  * It's gentle at low speed but very steep near full speed: the last doubling
    to 10 000 mm/min takes ~75 ms, ~1.3 m/s².
* **No ramp-down at the end of the queue:** when the queue runs out the
  counters stop dead at whatever speed they were running. The host must plan
  every slow-down itself.
* Step counters: `p0→s0`, `p1→s1`, `p2→s2`, `p3→s3`, no cross-talk.
* The counters start at 0 on power-up and **cannot be written**. Machine
  position = (counter − origin) × sign / steps-per-mm, with the origin kept on
  the PC (homing sets it).

From mm/min to an index (PlasmLogic `index_for` / `index_near`):

```
rate  = feed_mm_min / 60 × (dominant-axis steps / path mm)       [steps/s]
index = the table entry whose 7.2 MHz/(entry+1) is closest to rate (by ratio)
```

---

## 7. How PlasmLogic drives motion

### 7.1 Planning (`crates/mp-device/src/plan.rs`)

Each move is planned in index space, because that is the firmware's state:

1. **Geometry**: dominant-axis steps `n`, steps per path mm `k`, cruise index
   for the feed.
   * The acceleration limit is converted to dominant-axis steps/s² per axis:
     `accel_i · spm_i · n / n_i`, and the lowest one wins.
2. **Backward pass**: each move's exit index is limited by:
   * the corner to the next move: full speed up to 30°, then
     `((1+cos θ)/(1+cos θ₀))^2`;
   * how much braking room the following moves leave (`max_entry`);
   * the stop at the end (index 0).
3. **Emit**:
   * **Ramp-up stairs** where the firmware's ramp would be steeper than the
     axis acceleration: the target index is held back in steps of ~2 mm
     (`RAMP_STAIR_MM`).
   * Then cruise.
   * Then **deceleration segments** that drop the target index in groups of 8
     (`DECEL_GROUP`, ~16 % each), placed so the firmware has reached each lower
     index by the end of the segment. The planner assumes a ramp of 440/s
     (`PLAN_RAMP`, a bit below 470) so stops start early.
   * The last segment targets index 0 (~1.3 mm/s on X), so the machine stops
     slowly and exactly on the step.
4. Long pieces are split at 30 000 steps.

Tests run a model of the firmware on the planned commands and check:

* the end step is exact;
* the arrival speed is under 100 mm/min;
* the peak acceleration is ≈ 1.2× the setting;
* the cruise speed is within 2 % of the feed (X, Y, Z, diagonal).

### 7.2 Jobs: chunks, host ops and immediate commands (`crates/mp-app/src/machine.rs`)

* A job is a list of `Op`s (rapid, Z, torch on/off, dwell, cut, output,
  probe, expander, path start).
* It is cut into **chunks at host ops**: `Dwell`, `ProbeMaterial`,
  `ExpOutput`, `ExpWait`.
  * Each chunk is planned and **streamed**: commands go out while the
    controller's queue is under 2280, for at most 20 ms per tick.
  * At the end of a chunk PlasmLogic waits until the machine stands still (counters
    unchanged, queue 0, not braking). Then it carries out the host op: times
    the wait, probes, or switches the expander. Then it sends `0xCB` and the
    next chunk.
* **Why waits are timed on the PC.** An immediate command (Plasma Interface
  `0xCF`) goes out "when the queue is empty and the machine is still", which is
  also true while a queued `0x0A` dwell is running. On the first machine run the
  "before fire" macro's wait was still running when the torch fired. Timing
  waits on the PC fixed it; `0x0A` isn't used any more.
* **Immediate commands inside a job** (`0xCF`/`0xD0`) are held until:
  * the queue is 0;
  * two polls have shown no movement;
  * the controller is not braking.
* **Wait for ARC OK** (Plasma Interface):
  * after `0xCF` the stream holds until flag `0x1000`;
  * no arc in 3 s → retry (if set) or pause.
* **Pause**: `halt()` (torch off, `0xC8`), then wait for rest. Then
  `pick_resume_cmd` finds the first command whose segment isn't finished.
  Resume rebuilds the ops from there and re-pierces if the torch was cutting.
* **Arc loss**: three bad readings in a row while cutting (ARC OK flag, or
  arc voltage < 15 V with the interface):
  * pause, or with **ARC auto restart**: back up `restart_backup_mm` along the
    cut with the torch off, re-fire in the kerf, cut forward, carry on;
  * limits per contour and per job; skipped near the end of a contour.

### 7.3 Jogging

* Held jogs are streamed in short pieces (~0.1 s of travel, at least 0.5 mm),
  kept ~0.4 s ahead. If the PC or the app stops talking, the machine runs out
  of queue within a few mm.
* The first pieces follow the axis acceleration (`v = √(2·a·s)`).
* Release = `0xC8`. PlasmLogic then waits for rest before accepting the next motion
  command (commands that arrive meanwhile are deferred).
* Changing direction mid-jog brakes first, then starts again from where the
  machine actually stopped.
* "Go to" / "Move torch here" = one planned move (`move_planned`). PlasmLogic logs
  where the counters ended against the target.

### 7.4 Homing and probing (`crates/mp-app/src/homing.rs`)

The firmware's own homing commands aren't decoded, so PlasmLogic drives each axis and
watches the inputs on every tick.

1. If the switch is already closed, back away until it opens.
2. Fast toward the switch, in short pieces (0.03 s each, 3 kept queued), until
   the input closes.
3. Back off.
4. Slow touch. The counter where it closes becomes the soft limit on the home
   side.
5. Back off, and keep backing off (in back-off steps, up to ~25 mm) while the
   switch is still closed.

Dual Y ("Two Y motors", A output = second Y motor):

* both motors run together for the fast touch;
* each does its own slow touch, which squares the gantry;
* moves are counter-level, so A can move without Y.

Two lessons from the machine:

* Each step waits for rest and **re-sends moves the controller dropped**.
  After a stop it throws away anything queued until it is resumed.
* **No `0xC8` at the switch** [MACHINE, 2026-12-06]. PlasmLogic used to send a
  controlled stop when the switch closed. With so little queued, the queue ran
  dry before the ramp ended, and the controller stayed flagged "braking" at
  rest, dropping every back-off move: homing "froze until bumped". Now PlasmLogic just
  lets the ~0.1 s of queued pieces run out. If braking still sticks, it sends
  `0xCB` every ~0.5 s and fails with a message after ~5 s.
  * This is the leading explanation, **not yet confirmed** on the machine.

The material probe uses the same engine on the Material detect input:

* Z fast to "start detecting at", then slowly down until it closes, at most
  25 mm further.
* The plate height (+ correction) shifts every later Z of that contour.

---

## 8. RS485 Plasma Interface (USART2) [FW][BENCH]

* **54 000 baud, 8N1**, half duplex. PA1 = DE.
* Every 50 SysTicks the controller sends 2 bytes: `[m, m ^ 2]`.
  * `m = 2` while plasma start is on (flag `0x100`), else 0.
  * `m = 2` closes the interface's Plasma start contacts.
* The interface answers 6 bytes:
  `[0x01, v_lo, v_hi | arcok << 7, x_lo, x_hi, xor(bytes 0..4)]`
  * `v` = arc voltage counts (15 bits), `x` = a second value.
* **Scaling:** `v >= 3500` → 999 (over range), else `v × k / 8192`, with `k`
  from `0xCA p1`.
  * The interface reads **~288 counts per volt** at its input (bench: 460 counts
    at 1.58 V), so ~12 V maximum. It is meant for a divided arc voltage.
  * **MyPlasm's `k`** (USB capture 2026-12-12): 20:1 → 600, 1:1 → 590,
    1:1 at 50 % calibration → 295. 1:1 is the interface's **ARC HV RAW**
    terminal (0–300 V straight from the torch, its own divider inside), not
    the DV input. PlasmLogic now sends the same: RAW 590, DV 30 × ratio, times the
    calibration (50:1 = 1500 assumed, not captured). Max reading = 3499 × k /
    8192: RAW ~252 V, 20:1 ~256 V, 50:1 ~641 V.
  * Same capture: THC speed 90 → 50 changed `0xCA p4` 77 → 91; transfer
    height and Wait for arc don't change `0xCA`.
* The arc-OK window (21..199 V) and the `0xFE s0` value use the scaled
  value.
* **Firmware THC** (TIM3 ISR): with `0xCA p4 > 0`, plasma start on and flag
  `0x4000`, it steps Z when the voltage is outside target ±1 V (31..199).
  PlasmLogic keeps `p4 = 0` with THC run by Software. With THC run by Controller
  (build 14) it sends target, delay and rate, and cuts go as `0x01` moves.
  Details in 8.1.

### 8.1 Firmware THC in detail [FW][HOST] (2026-12-09, not bench-tested)

RAM: target volts `0x2000002C` (`0xCA p0`), arc scale `0x2000005C` (`p1`),
`0x20000074` (`p2`, use unknown), rate `0x20000068` (`p4`), arc volts
`0x20000044`, THC delay countdown `0x20000048`, pending manual Z steps
`0x20000018`, step counters X/Y/Z/A `0x2000004C/50/54/58`.

* **Arming.** `0xCF` (plasma start) clears `0x4000` and sets the countdown to
  1 000 000 (never runs out in practice). `0xCA` with `p4 = 0` sets it to
  10 000 000; with `p4 > 0` **while plasma start is on** it sets 20, and
  `0x4000` comes on when it runs out. So THC starts when the host re-sends
  `0xCA` after the arc is up. `p4 = 0` stops stepping at once.
* **Each TIM3 tick** (only with plasma start, `0x4000`, target > 0, rate > 0):
  * volts above target + 1 and under 200, **and Z counter > 0** → one step,
    Z counter − 1 (torch down);
  * volts under target − 1 and 31 or more → one step, Z counter + 1 (up);
  * the timer period follows the error: ±0–1 V none, 2 V = rate × 10,
    3 V = rate × 5, 4 V = rate × 2, 5 V and more = rate (shortest);
  * flags `0x1000000` (lowering) / `0x800000` (raising) and `0x2000` (step
    pending) are set while it steps.
* **Direction follows the counter**, as for queued moves: down = counter − 1,
  with the DIR pin flipped only by the firmware's own Z reverse bit (`0xCD p0`
  bit 2). PlasmLogic reverses Z in software (`invert_dir`), so with PlasmLogic's Z "reverse"
  ticked the firmware THC would drive the torch **the wrong way**.
* **It never lowers below Z counter 0**, i.e. below where Z was at power-on.
* **Queued moves undo it.** `0x1E` works out each axis's steps from the
  counters when the move starts, so a later move with a fixed Z target takes
  the THC correction back out. MyPlasm re-reads its Z from the counter after
  every contour; how its moves inside a contour keep the correction is not
  known yet (a USB capture of MyPlasm cutting with THC would settle it).
* **MyPlasm's settings → `0xCA`:** `p0` = THC volts, `p1` = arc scale, `p2` =
  a setting ÷ 2 (not identified), `p4` = `(100 − speed)² / 100 + 10` (at least
  2) with THC speed 0–100. THC speed 0 = "AUTO": speed = factor × cut feed /
  5000, 0–100.
* **Z keys during a MyPlasm job:** with THC on they change the target volts
  (up = arc volts + 2, down = arc volts − 5) and re-send `0xCA`; with THC off
  they send `0xD6 p2 = ±steps`.
* **`0xD6`** puts `p2` steps into `0x20000018`; TIM3 steps them out on Z (one
  per tick) whenever no `0x1E` move is running.

### 8.2 Other firmware facts found 2026-12-09 [FW][HOST]

* **`0xCD p0` bits 0–3 = motor direction reverse** for X, Y, Z, A, done in the
  firmware (the DIR pin is flipped; counters are not). These are MyPlasm's
  per-axis "reverse" boxes. Since build 14 PlasmLogic sets bit 2 when Z is
  reversed (so the counter counts up with Z going up); X and Y are still
  reversed in software.
* **Step counters:** queued `0x06` sets them (8.3). They read **1234** each
  after a power cut (seen in the capture), not 0. MyPlasm writes its saved
  position back with `0x06` after an outage. PlasmLogic keeps offsets on the PC and
  saves them to `%APPDATA%\PlasmLogic\position.toml` (see `SavedPos` in
  `machine.rs`). `0xCD` flag `0x100000` still set at connect = the controller
  stayed on.
* **`0x1F`** moves only Y and A (`p1`, `p3`); MyPlasm uses it for the rotary.
* **`0x0E 0x0F 0x10 0x15 0x16 0x17`** start the firmware's switch searches
  (move states `0x0D 0x10 0x13 0x16 0x19 0x1C`), one per axis / direction.
* MyPlasm's `store\store.org` is a backup copy of its settings file
  `store.fms`, not a position.
* **Watchdog:** a valid reply reloads `0x2000000A = 30`. With `0xCD p0` bit
  `0x20000` set and no reply for ~30 periods, the firmware **brakes all motion**
  (sets `0x20000`, then stops and drops the queue).
* The PC can't send its own bytes on RS485. The firmware only ever sends the
  2-byte poll, so extra outputs need another device. PlasmLogic's I/O expander
  (below) does that.

### 8.3 What MyPlasm actually sends (USB capture 2026-12-10) [CAPTURE][FW]

Logged with the shim `ftd2xx.dll` (`tools/ftd2xx-shim`) on the shop laptop,
MyPlasm with firmware 1.2.49. Decode logs with `plasmlogic usblog <file>`.
The queued `0x01–0x0D` jump table was read from the firmware bytes (TBB at
`0x08001F82`, handlers `0x08001FC6–0x08002200`).

**MyPlasm never sends `0x1E`.** It uses these instead:

| Cmd | Params | Firmware does |
|---|---|---|
| `0x01` | `p0` X, `p1` Y (absolute steps), `p2` THC, `p4` speed index | XY-only move (Z untouched, so THC corrections survive). `p2 = 1`: THC arms after the `0xCA p2` delay (`0x20000074` → countdown `0x20000048`). `p2 = 0`: countdown = 10 000 000, THC off for the move. Both clear `0x4000`. |
| `0x02` | `p2` Z, `p4` speed | Z move to `p2` (states 9 up / 10 down). |
| `0x03` | – | torch on, queued (sets `0x100`, countdown 1 000 000, `0x20000007 = 100`). |
| `0x04` | `p4` speed index | sets the current speed index (`0x20000010` and the ramp start). |
| `0x05` | – | torch off, queued (clears `0x100` and `0x4000`). |
| `0x06` | `p0..p3` | **sets the X, Y, Z, A counters** (`0x2000004C/50/54/58`). |
| `0x07` | `p4` low byte | acceleration / ramp step (`0x20000004`); MyPlasm sends 20 or 50. |
| `0x09` | `p2` offset, `p4` speed | Z move to touch point (`0x20000070`) + `p2`. |
| `0x0A` | `p0` | dwell, `p0 × 10` ticks (`0x20000034`). |
| `0x0B` | – | wait for arc OK (`0x1000`) or stop. |
| `0x0C` | `p2` lowest Z, `p4` speed, `p0` 51, `p1` 660 | touch-off: Z down until input `0x10`/`0x20` (or flag `0x800`); stores the touch point for `0x09`. Fails with flags `0x30000` if Z counter drops below 11. If the sensor is already on at the start: stop and error 9 (`0x20000005`). |

**Sequences seen:**

* **Connect:** `FE FD FF`, `0A` (p4 500), `C9`, `CA ×2`, `CD 0x20006` (Y and Z
  reversed in the firmware), `64`, then `C8 D3 D5 CE 0` (safe state), `64`.
  Then `FE` and `FF` alternately ~30 times a second.
* **`0xFF` = read position:** reply `s0..s3` = X Y Z A counters.
* **Jog:** `CC`, `07 50`, `04 117`, `01` to (soft limit − ramp) at 225, `01`
  to the soft limit at 117, `05`. Key up: `C8 135`, `D3`, `D5`, `CE 0`.
* **Program end / stop:** `0A 2`, `C8`, `D3`, `D5`, `CE 0`.
* **Home X/Y:** `0E` (X), `06` with X = −480, `16` (Y), `06` with Y = 125405.
  Z is kept.
* **Z Ref:** no motion. `CC`, `CB`, **`06` with Z = 40000** (the current X, Y
  kept). Most presses sent only `CC 64 0A C8` (MyPlasm skipped it).
* **Cut start:** `CE 0`, `CA`, rapids `01 p2=0`, `0A 50`, then
  `07 20`, `04 126`, `0C` down to Z 0 at 146, `09 +429` at 181, `09 +700` at
  126 (pierce height), `03`, `0A 10`, `03`, `0A 200` (pierce delay), `09 +505`,
  `09 +320` (cut height), then the contour as `01` moves, then `05`.
* **Power cut:** counters read 1234, 1234, 1234; MyPlasm sent `06` with its
  saved position.

**What it means for PlasmLogic:**

* The Z counter must sit well above 0 (MyPlasm uses 40000 at the top). Firmware
  THC never lowers below Z 0, and a touch-off fails below Z 11. When the
  counter was near 0, every touch-off ran out with "plate not found".
* Firmware THC needs XY-only moves (`0x01` with `p2 = 1`), not `0x1E`.
* Position after a power cut can be written straight back with `0x06`.
* No THC-on cut was captured: the arc voltage read 0 V (max 20 V). Still to
  capture: a cut with THC on.

---

## 9. Safety facts to design around

* **Plasma start (`0x100`) survives every stop.** PlasmLogic sends `0xD0` on every
  stop, pause, E-STOP and lost arc. If the PC or USB dies mid-cut, the
  controller keeps the contacts closed, so **the E-STOP must cut the plasma in
  hardware**.
* Inputs are polled by the PC (≈30 Hz moving). E-STOP and limits in PlasmLogic are
  software: wire the real E-STOP to cut power too.
* Queued moves run out within a few mm (jogs) or at the end of the planned
  move. Nothing keeps the machine moving without the PC except what is already
  queued (up to 2400 commands in a job).
* After a power cycle the counters read 1234 and the parameter set is gone: PlasmLogic
  reloads it and asks for homing again.

---

## 10. I/O expander protocol (PlasmLogic's own, not MyPlasm)

An Arduino / ESP32 on its own COM port (`firmware/expander/expander.ino`), plain
Win32 serial, **115 200 8N1, DTR on, RTS off** (RTS would reset an ESP32). Text
lines ending `\n`:

| Direction | Line | Meaning |
|---|---|---|
| PlasmLogic → board | `?` | who are you |
| PlasmLogic → board | `S<hex>` | all outputs, bit 0 = output 1. Sent on change and at least every 250 ms. |
| PlasmLogic → board | `M<n>` | machine state for the status LED, with every `S`: 0 idle, 1 running, 2 paused, 3 E-STOP |
| board → PlasmLogic | `MPX <outputs> <inputs> <name>` | answer to `?`, and at start-up |
| board → PlasmLogic | `I<hex>` | inputs, bit 0 = input 1. Sent on change and at least every 250 ms. |

* The board switches everything off after 1.5 s without a line.
* PlasmLogic treats 2 s of silence as "board lost": inputs read as off, so "Required"
  inputs pause the job.

---

## 11. CLI tools for checking a controller

`plasmlogic <command>` (real controller unless noted):

| Command | What it does |
|---|---|
| `devices` | list FTDI descriptions |
| `probe` | read-only: version, counters, queue, flags, inputs |
| `bench [--axes 0,1,2] [--steps 400] [--period 1000]` | moves each axis with a known speed value and logs which counter moves and how fast (settled the axis order and speed units of `0x1E`); outputs untouched |
| `hwtest` | end-to-end test of the GUI's machine thread (no motors needed): jog + release, a step move, a job with pause/resume, a job with STOP; prints speeds and states |
| `stoptest` | `0xC8` timing, and when the controller accepts moves again |
| `movetest --mm 3 [--config F]` | small X move and back, prints counters and flags |
| `jogtest --ms 500 [--config F]` | the GUI's jog path: hold X+, release, return |
| `rs485log [--secs N] [--ms M]` | CSV of what the controller relays from the Plasma Interface |
| `import <file> [--scale S]` | (offline) import and print paths |
| `simulate <file> [--params F] [--config F]` | (offline) plan a job against the simulated controller |

Set `PLASMLOGIC_TRACE=1` to log every command to stderr.

---

## 12. Not working or not mapped yet

### Not mapped

1. `0x0D`, `0x01` with `p2 = 2` (seen during MyPlasm's homing), `0x0C` `p0`/`p1` (51, 660).
2. Firmware homing `0x0E–0x17` (MyPlasm uses `0x0E` and `0x16` in milling mode, section 13). `0xCD` `p1` = 3 is rotary mode.
3. `0xD1`, and `0xCA p2` (THC delay? MyPlasm sends a setting ÷ 2).
4. Event codes in reply byte `0x16` (1 and 3 = alarm in MyPlasm).
5. `0x0A` dwell: `p0 × 10` ticks, tick length not measured.
6. Exactly when the braking flag clears after `0xC8` if the queue empties during the ramp (7.4).
7. The order of the seven numbers in `store\par_*` is worked out from MyPlasm's window: speed, speed 2, cut height, THC volts, pierce height, pierce ms, travel height.
8. `0xCA p1` for the 50:1 divider: 1500 is assumed (30 per ratio step), not captured.
9. MyMiniCAD .2d units: 0.1 mm, worked out from MyPlasm's example files.
10. A MyPlasm cut with THC on has never been captured: how it keeps the THC correction inside a contour, how often it re-sends `0xCA`.

### Not working / beta

- **THC** (beta). Works in simulation, not proven on the machine yet.
- **THC run by the controller** (firmware THC): built from the firmware, never tried on the machine. With Z reversed in software it would drive the wrong way (8.1).
- **Height map** (beta). Doesn't allow for the metal warping while it's cut.
- **Jog wheel** (beta).
- **Step jog** has frozen a couple of times on the machine, not found yet.
- **Homing** didn't start on the first try twice after power-on, cause not found. It now shows a popup with the reason.
- **No A axis / rotary.** The A output is only used as a second Y motor.
- **No firmware update.** PlasmLogic doesn't flash the controller.

Fastest way to settle most of these: a traffic log of MyPlasm on the machine,
with `tools/ftd2xx-shim` (decode with `plasmlogic usblog <file>`).

## 13. Rotary, milling and oxy (seen in MyPlasm)

From a capture of MyPlasm (Dec 2026): high speed THC, rotary setup and a
rotary job, then milling, oxy and THC on / off. PlasmLogic doesn't do any of
these yet.

### What the controller sees

| MyPlasm setting | Sent to the controller |
|---|---|
| High speed THC | `0xCA` rate (`p4`) 91 → 35. Nothing else. |
| Rotary mode on | `0xCD` `p1` (mode) 1 → 3. Back to 1 when rotary is off. |
| Rotary ratio (1:5, 1:10, 1:250), tube size, radius | nothing: worked out on the PC |
| Rotary Y=0, X=0 buttons | queued `0x06` (sets the counters), after `0xCB` |
| A+ / A- jog | `0x1E` moves with only A changing |
| Rotary job | `0x1F` moves (Y and A only) and `0x02` Z moves. X stays put: the drawing's X goes to A. |
| THC on / off | `0xCA` `p3` 1 → 0, and `0xCD` config bit `0x10000` cleared (0x30006 → 0x20006) |
| Milling mode | nothing new: same mode 1. Depth and step-down are planned on the PC (`0x01` / `0x02` moves). |
| Milling home | firmware homing: `0x0E` and `0x16` switch searches, with `0x07` / `0x04` first |
| Oxy mode | `0x03` (torch on, queued) `p0` = preheat time in ms (10 s → 10000), `p2` = preheat height as a Z count. Plasma sends `p0` 50 then 10. Then `0x0A` dwell. |

### Still not known

- What mode 3 changes inside the firmware (A as rotary instead of a second Y?).
- `0x03` `p0` / `p2` meaning in the firmware: only seen, not read.
- How the rotary ratio maps a drawing's X to A steps (on the PC, so it can be
  worked out from the job moves in the capture).
