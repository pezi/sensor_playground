# Grove Infrared Receiver Node for Sensor Playground (Rust)

This Rust program implements the Sensor Playground sensor interface
on single-board computers (Raspberry Pi & co.) with a
[Grove Infrared Receiver](https://wiki.seeedstudio.com/Grove-Infrared_Receiver/)
(38 kHz remote-control receiver) — a **push** node: it decodes the NEC
protocol of an infrared remote control and tells the Sensor Playground
app about every key event:

| Direction | Message | Meaning |
|-----------|---------|---------|
| node → app | `{"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}` | key pressed |
| node → app | `{"key":"up","repeat":true,"protocol":"NEC","address":59,"command":13}` | key still held (repeat) |

| Field | Value |
|-------|-------|
| `key` | `up`, `down`, `left`, `right`, `ok` — or `unknown` for a key that is in no [key table](#key-tables) |
| `repeat` | `true` for the repeat codes a remote sends every ~108 ms while a key is held |
| `protocol` | always `"NEC"` |
| `address`, `command` | the decoded NEC address and command (integers) |

It serves a **WebSocket** (`ws://`, port 9132, `X-Api-Key` handshake
header) instead of HTTPS REST, plus UDP discovery on port 9133
(discovery type `IR_REMOTE`). Nothing is sent when a client connects —
a remote control has no current state.

It is the Rust counterpart of
[`../../python/ir_remote/`](../../python/ir_remote/)
and speaks the identical wire protocol.

- BLE GATT server (`"transport": "ble"`), like the Python node and the
  ESP32 sketch — Linux only, run as **root** (kernel advertising
  workaround, see [`../bme680/README.md`](../bme680/README.md)).
  Over BLE each key event arrives as a notify on the data
  characteristic; this is a pure push node, so there are no commands.

> **How it works.** The receiver module demodulates the 38 kHz carrier:
> its output idles HIGH and is LOW while it sees an IR burst. A NEC
> frame is a 9 ms burst and a 4.5 ms pause, then 32 bits — each a
> 562 µs burst followed by a 562 µs (0) or 1687 µs (1) pause. The node
> times these pulses via kernel-timestamped GPIO edge events (character
> device, `/dev/gpiochipN`, gpiocdev crate) — a userspace polling loop would add
> milliseconds of jitter, more than the difference between a 0 and a 1.
> There is no extension-hat option: the Arduino-based hats are polled
> over I2C and cannot time the pulses.

## Supported Platforms

| Board | Notes |
|-------|-------|
| Raspberry Pi | `gpio_chip: "/dev/gpiochip0"`; the SIG pin is a plain GPIO |

### Wiring

| Pi Pin | Grove Pin |
|--------|-----------|
| GPIO 5 (Pin 29, `pin` in config) | SIG (yellow) |
| — | NC (white, not connected) |
| 3.3V (Pin 1) | VCC (red) |
| GND (Pin 6) | GND (black) |

> Power the module from **3.3V**: its output swings to VCC, and the
> Pi's GPIOs are not 5V tolerant.

`pin` is the BCM number on `/dev/gpiochip0`; set `gpio_chip` for boards
where the header lives on another chip. This also covers the Seeed
Grove Base Hat — its digital ports are wired straight to the Pi (port
D5 is GPIO 5). The node enables the internal pull-up, so the line idles
HIGH even with the module unplugged.

## Configuration

`config.json` (copy of [`config.example.json`](config.example.json)):

| Key | Default | Meaning |
|-----|---------|---------|
| `api_key` | — (required) | key the app must present |
| `hostname` | system hostname | name shown in the app |
| `sensor_name` | `"IR_REMOTE"` | UDP discovery type |
| `gpio_chip` | `"/dev/gpiochip0"` | GPIO character device |
| `pin` | — (required) | GPIO line of the SIG pin |
| `remotes` | the two built-in remotes | [key tables](#key-tables) |
| `transport` | `"wifi"` | `"wifi"` or `"ble"` |
| `emulation` | `false` | generate key events without hardware |

## Key tables

The node knows two remotes out of the box:

| Remote | NEC address | up | down | left | right | ok |
|--------|-------------|----|------|------|-------|----|
| FriendlyARM | `0x3B` (59) | `0x0D` (13) | `0x15` (21) | `0x10` (16) | `0x12` (18) | `0x11` (17) |
| LG TV | `0x04` (4) | `0x40` (64) | `0x41` (65) | `0x07` (7) | `0x06` (6) | `0x44` (68) |

A key is identified by address **and** command. Standard NEC remotes
have an 8-bit address; extended NEC remotes send two address bytes,
which the node reports as one 16-bit address (first byte low). A
configured address matches the decoded address itself, its byte-swapped
form, or its low byte alone.

### Adding your own remote

Any NEC remote works — keys that are in no table are still pushed, as
`"key":"unknown"` with their address and command, and logged:

```
Unknown key: NEC address 128 (0x80), command 26 (0x1A) — add it to "remotes" in config.json
```

Press the five keys you want to use, note the numbers, and list the
remote under `remotes` in `config.json` (JSON has no hex notation, so
use the decimal values):

```json
"remotes": [
  { "name": "FriendlyARM", "address": 59, "up": 13, "down": 21, "left": 16, "right": 18, "ok": 17 },
  { "name": "LG TV", "address": 4, "up": 64, "down": 65, "left": 7, "right": 6, "ok": 68 },
  { "name": "My remote", "address": 128, "up": 26, "down": 27, "left": 4, "right": 6, "ok": 5 }
]
```

`remotes` **replaces** the built-in table, so keep the two default
entries (as in `config.example.json`) if you still want them. A key you
leave out of an entry simply never matches.

A remote that speaks another protocol (Sony SIRC, RC5, RC6, ...) is not
decoded; the node then logs `Ignored IR burst (N pulses): not a valid
NEC frame`.

## Setup

Install Rust and the build prerequisites as described in
[`../bme680/README.md`](../bme680/README.md). The nodes form one Cargo
workspace. On a non-Pi development host, build from this folder
normally:

```bash
cargo build --release
cp config.example.json config.json    # edit: api_key, pin
```

For a native Raspberry Pi build, `rustc 1.97.1` can crash with
`SIGSEGV`. Use the verified Rust 1.96.0 workaround and compile one job
at a time (see the [diagnosis and power checks](../bme680/README.md#native-raspberry-pi-builds)):

```bash
rustup toolchain install 1.96.0 --profile minimal
rustup override set 1.96.0
cargo build --release -j 1
```

## Emulation

Set `"emulation": true` in `config.json` to run the node without any
hardware — it then cycles through up, right, down, left, ok on the
FriendlyARM remote, one key press per second. Works on any machine
(macOS/Windows included) and with both transports.

## Usage

```bash
../target/release/sensor_node_ir_remote
```

> Only one Sensor Playground node can run per board at a time — all
> nodes share ports 9132/9133.

## Testing

```bash
# key events, e.g. with websocat:
websocat -H "X-Api-Key: your-sensor-api-key" ws://<ip>:9132

# decoder, key table and repeat handling (runs on any machine):
cargo test
```

Point the remote at the receiver and press a key; each event prints as
a JSON line. Hold the key and `"repeat":true` messages follow.

## Running as a Service

Use the systemd template from [`../bme680/README.md`](../bme680/README.md)
with the unit name `sensor-playground-ir_remote-rust.service`.

## Deviations from the Python node

- The GPIO is read through the character device (gpiocdev, kernel edge
  events); `gpio_chip` is the device path.
