// PlasmLogic I/O expander
// ------------------------
// Turns an Arduino (Uno, Nano, Mega, Leonardo, Pro Micro) or an ESP32
// (classic, C3, S3) into extra outputs and inputs for PlasmLogic: relays,
// tower lights, a buzzer, an air-pressure switch, door switches...
//
// 1. Check the pins for your board below (up to 32 outputs / 32 inputs).
// 2. Upload with the Arduino IDE. ESP32-C3 / S3 boards with USB on the chip
//    (C3 Zero, C3 SuperMini, S3 Zero): Tools -> "USB CDC On Boot" -> Enabled.
// 3. In PlasmLogic: Settings -> Expander -> pick the board's COM port, Save. List the
//    same number of outputs and inputs there and name them.
//
// Inputs: a switch from the pin to GND (internal pull-ups; closed = on).
// Outputs: drive relay modules / transistors, never a load straight from a pin.
// Safety: every output goes off when PlasmLogic has been silent for 1.5 s
// (program closed, USB unplugged, PC crashed).
//
// Status light (RGB WS2812 on ESP32 boards, or a plain LED):
//   no PlasmLogic          short dim red blink every 2 s (board alive, waiting)
//   PlasmLogic connected   slow blue flash
//   job running    green flash
//   job paused     amber, steady
//   E-STOP         fast red flash
//
// Protocol (text lines, '\n'):
//   PlasmLogic -> board:  "?"        board answers "MPX <outputs> <inputs> <name>"
//                            then "FW <firmware> (<chip>)"
//                            and "BD <board>" (the board picked in the Arduino IDE)
//                 "S<hex>"   all outputs (bit 0 = output 1), at least every 250 ms
//                 "M<n>"     machine state: 0 idle, 1 running, 2 paused, 3 E-STOP
//   board -> PlasmLogic:  "I<hex>"   inputs (bit 0 = input 1), on change and every 250 ms

// ------------------------------------------------------------------ pins
// -1 = no status light of that kind.

#if defined(CONFIG_IDF_TARGET_ESP32C3)
// ESP32-C3 Zero / SuperMini. NEVER use GPIO 18/19 (the USB port) or 11-17
// (flash). 2, 8, 9 are boot pins: left free.
const uint8_t OUT_PINS[] = {0, 1, 3, 4, 5, 6};
const uint8_t IN_PINS[] = {7, 20, 21};
const int STATUS_RGB_PIN = 10;  // WS2812 on the C3 Zero (SuperMini: -1, LED on 8)
const int STATUS_LED_PIN = -1;


#elif defined(CONFIG_IDF_TARGET_ESP32S3)
// ESP32-S3 (S3 Zero, DevKitC). NEVER use 19/20 (USB), 26-37 (flash / PSRAM);
// 0, 3, 45, 46 are boot pins.
const uint8_t OUT_PINS[] = {1, 2, 4, 5, 6, 7, 8, 9};
const uint8_t IN_PINS[] = {10, 11, 12, 13};
const int STATUS_RGB_PIN = 21;  // S3 Zero: 21 · DevKitC-1: 48 (v1.0) or 38 (v1.1)
const int STATUS_LED_PIN = -1;

#elif defined(CONFIG_IDF_TARGET_ESP32)
// Classic ESP32 DevKit (WROOM). Avoid 0, 2, 12, 15 (boot pins), 6-11 (flash)
// and 34-39 for inputs (no pull-ups).
const uint8_t OUT_PINS[] = {16, 17, 18, 19, 21, 22, 23, 25};
const uint8_t IN_PINS[] = {26, 27, 32, 33};
const int STATUS_RGB_PIN = -1;
const int STATUS_LED_PIN = 2;  // blue LED on most DevKits

#elif defined(ESP32)
#error "Another ESP32 type: add a pin block for it above (check its pinout for USB, flash and boot pins)"

#else
// Uno / Nano / Mega / Leonardo / Pro Micro. A0-A5 work as digital pins too.
const uint8_t OUT_PINS[] = {2, 3, 4, 5, 6, 7, 8, 9};
const uint8_t IN_PINS[] = {10, 11, 12, A0};
const int STATUS_RGB_PIN = -1;  // WS2812 needs an ESP32 here (or a NeoPixel library)
const int STATUS_LED_PIN = LED_BUILTIN;
#endif

// Most relay modules switch on when their input is pulled LOW: then true.
const bool OUT_ACTIVE_LOW = true;
// Name PlasmLogic shows (call it what it does: "Tower lights", "Air and door"...).
const char *BOARD_NAME = "Expander";
// Firmware name and version PlasmLogic shows. Change the version when you change
// the sketch, so you can tell which one is on the board.
const char *FIRMWARE = "PlasmLogic expander 1.2";

#if defined(CONFIG_IDF_TARGET_ESP32C3)
const char *CHIP = "ESP32-C3";
#elif defined(CONFIG_IDF_TARGET_ESP32S3)
const char *CHIP = "ESP32-S3";
#elif defined(ESP32)
const char *CHIP = "ESP32";
#elif defined(ARDUINO_AVR_MEGA2560)
const char *CHIP = "Mega 2560";
#elif defined(ARDUINO_AVR_LEONARDO) || defined(ARDUINO_AVR_MICRO)
const char *CHIP = "ATmega32U4";
#elif defined(ARDUINO_AVR_UNO) || defined(ARDUINO_AVR_NANO)
const char *CHIP = "ATmega328P";
#else
const char *CHIP = "Arduino";
#endif

// The board picked in Tools -> Board. ESP32 boards pass its name in;
// the classic AVR boards only a marker, so those are named here. Unknown:
// empty, and PlasmLogic shows no board.
#if defined(ARDUINO_BOARD)
const char *BOARD = ARDUINO_BOARD;
#elif defined(ARDUINO_AVR_NANO)
const char *BOARD = "AVR_NANO";
#elif defined(ARDUINO_AVR_UNO)
const char *BOARD = "AVR_UNO";
#elif defined(ARDUINO_AVR_MEGA2560)
const char *BOARD = "AVR_MEGA2560";
#elif defined(ARDUINO_AVR_LEONARDO)
const char *BOARD = "AVR_LEONARDO";
#elif defined(ARDUINO_AVR_MICRO)
const char *BOARD = "AVR_MICRO";
#elif defined(ARDUINO_AVR_PRO)
const char *BOARD = "AVR_PRO";
#else
const char *BOARD = "";
#endif
// Status light brightness (0-255) and colour order: if red and green come
// out swapped on your board, set RGB_SWAP_RG to true.
const uint8_t RGB_BRIGHT = 40;
const bool RGB_SWAP_RG = false;

const uint32_t WATCHDOG_MS = 1500;  // outputs off after this long without PlasmLogic
const uint32_t REPORT_MS = 250;     // send the inputs at least this often
const uint32_t DEBOUNCE_MS = 20;    // an input must be steady this long

// ------------------------------------------------------------------ code

const uint8_t N_OUT = sizeof(OUT_PINS) / sizeof(OUT_PINS[0]);
const uint8_t N_IN = sizeof(IN_PINS) / sizeof(IN_PINS[0]);

uint32_t outputs = 0;  // what PlasmLogic asked for
uint32_t inputs = 0;   // debounced, 1 = closed
uint32_t rawPrev = 0;
uint32_t rawSince = 0;
uint32_t lastHost = 0;
uint32_t lastReport = 0;
bool hostAlive = false;
uint8_t machine = 0;   // 0 idle, 1 running, 2 paused, 3 E-STOP
uint32_t lightShown = 0xFFFFFFFF;
char line[24];
uint8_t lineLen = 0;

void writeOutputs(uint32_t bits) {
  for (uint8_t i = 0; i < N_OUT; i++) {
    bool on = bits & (1UL << i);
    digitalWrite(OUT_PINS[i], (on != OUT_ACTIVE_LOW) ? HIGH : LOW);
  }
}

uint32_t readInputs() {
  uint32_t v = 0;
  for (uint8_t i = 0; i < N_IN; i++) {
    if (digitalRead(IN_PINS[i]) == LOW) v |= 1UL << i;  // closed to GND
  }
  return v;
}

// Colour as 0xRRGGBB (full scale; dimmed by RGB_BRIGHT).
void showLight(uint32_t rgb) {
  if (rgb == lightShown) return;  // only write on a change
  lightShown = rgb;
  uint8_t r = ((rgb >> 16) & 0xFF) * RGB_BRIGHT / 255;
  uint8_t g = ((rgb >> 8) & 0xFF) * RGB_BRIGHT / 255;
  uint8_t b = (rgb & 0xFF) * RGB_BRIGHT / 255;
  if (RGB_SWAP_RG) {
    uint8_t t = r;
    r = g;
    g = t;
  }
#if defined(ESP32)
  if (STATUS_RGB_PIN >= 0) {
#if defined(ESP_ARDUINO_VERSION_MAJOR) && ESP_ARDUINO_VERSION_MAJOR >= 3
    rgbLedWrite(STATUS_RGB_PIN, r, g, b);
#else
    neopixelWrite(STATUS_RGB_PIN, r, g, b);
#endif
  }
#endif
  if (STATUS_LED_PIN >= 0) digitalWrite(STATUS_LED_PIN, rgb ? HIGH : LOW);
}

// Blink pattern: on for `on` ms of every `period` ms.
bool blink(uint32_t now, uint32_t period, uint32_t on) {
  return now % period < on;
}

void updateLight(uint32_t now) {
  const uint32_t BLUE = 0x0000FF, GREEN = 0x00FF00, AMBER = 0xFF7000, RED = 0xFF0000, DIM_RED = 0x400000;
  if (!hostAlive) {
    showLight(blink(now, 2000, 80) ? DIM_RED : 0);
  } else if (machine == 3) {
    showLight(blink(now, 250, 125) ? RED : 0);
  } else if (machine == 2) {
    showLight(AMBER);
  } else if (machine == 1) {
    showLight(blink(now, 1000, 500) ? GREEN : 0);
  } else {
    showLight(blink(now, 2000, 700) ? BLUE : 0);  // connected: slow blue
  }
}

void hello() {
  Serial.print("MPX ");
  Serial.print(N_OUT);
  Serial.print(' ');
  Serial.print(N_IN);
  Serial.print(' ');
  Serial.println(BOARD_NAME);
  Serial.print("FW ");
  Serial.print(FIRMWARE);
  Serial.print(" (");
  Serial.print(CHIP);
  Serial.println(')');
  // The board picked in Tools -> Board (the IDE passes it in, e.g.
  // AVR_NANO, ESP32C3_DEV). Not sent when the IDE doesn't give one.
  if (BOARD[0]) {
    Serial.print("BD ");
    Serial.println(BOARD);
  }
}

void report() {
  Serial.print('I');
  Serial.println(inputs, HEX);
  lastReport = millis();
}

void handleLine() {
  line[lineLen] = 0;
  if (line[0] == '?') {
    hello();
    report();
  } else if (line[0] == 'S') {
    outputs = strtoul(line + 1, nullptr, 16);
    writeOutputs(outputs);
  } else if (line[0] == 'M') {
    machine = (uint8_t)strtoul(line + 1, nullptr, 10);
  }
  lastHost = millis();
  hostAlive = true;
}

void setup() {
  for (uint8_t i = 0; i < N_OUT; i++) {
    pinMode(OUT_PINS[i], OUTPUT);
  }
  writeOutputs(0);
  for (uint8_t i = 0; i < N_IN; i++) {
    pinMode(IN_PINS[i], INPUT_PULLUP);
  }
  if (STATUS_LED_PIN >= 0) pinMode(STATUS_LED_PIN, OUTPUT);
  showLight(0);
  Serial.begin(115200);
  inputs = rawPrev = readInputs();
  hello();
}

void loop() {
  while (Serial.available()) {
    char c = Serial.read();
    if (c == '\n' || c == '\r') {
      if (lineLen > 0) handleLine();
      lineLen = 0;
    } else if (lineLen < sizeof(line) - 1) {
      line[lineLen++] = c;
    }
  }

  uint32_t now = millis();
  if (hostAlive && now - lastHost > WATCHDOG_MS) {
    hostAlive = false;
    machine = 0;
    outputs = 0;
    writeOutputs(0);
  }

  uint32_t raw = readInputs();
  if (raw != rawPrev) {
    rawPrev = raw;
    rawSince = now;
  } else if (raw != inputs && now - rawSince >= DEBOUNCE_MS) {
    inputs = raw;
    if (hostAlive) report();
  }
  // Only talk while PlasmLogic listens: on USB-on-chip boards an unread port makes
  // every print wait for its timeout.
  if (hostAlive && now - lastReport >= REPORT_MS) {
    report();
  }
  updateLight(now);
}
