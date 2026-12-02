# Grove Infrared Receiver Node for Sensor Playground (Node.js)

This Node.js program implements the Sensor Playground sensor interface
on single-board computers (Raspberry Pi & co.) with a
[Grove Infrared Receiver](https://wiki.seeedstudio.com/Grove-Infrared_Receiver/)
(38 kHz remote-control receiver) — a **push** node that tells the
Sensor Playground app about every key event of an infrared remote
control:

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

It is the Node.js counterpart of
[`../../python/ir_remote/`](../../python/ir_remote/) and speaks the
identical wire protocol.

- BLE is **not** supported in this port; `"transport": "ble"` falls back
  to Wi-Fi with a warning (use the Python or Rust node for BLE).

> **Emulation only.** The NEC protocol is timing-critical: a bit is a
> 562 µs (0) or 1687 µs (1) pause between two IR bursts, so the frame
> has to be decoded from kernel edge timestamps — no Node.js GPIO path
> delivers those timestamps (a JavaScript polling loop adds milliseconds
> of jitter, more than the pulse difference). There is no extension-hat
> option either: the Arduino-based hats are polled over I2C and cannot
> follow those pulses. With `"emulation": false` the node prints an
> error and exits; use the Python, Go or Rust node for the real sensor.

## Supported Platforms

| Board | Notes |
|-------|-------|
| Any machine with Node.js ≥ 18 | emulation only (see above) |

### Wiring (for the Python/Go/Rust nodes)

| Pi Pin | Grove Pin |
|--------|-----------|
| GPIO 5 (Pin 29, `pin` in config) | SIG (yellow) |
| — | NC (white, not connected) |
| 3.3V (Pin 1) | VCC (red) |
| GND (Pin 6) | GND (black) |

> Power the module from **3.3V**: its output swings to VCC, and the
> Pi's GPIOs are not 5V tolerant.

## Configuration

`config.json` (copy of [`config.example.json`](config.example.json)) has
the same keys as the Go and Rust nodes, so one file works for all ports:

| Key | Default | Meaning |
|-----|---------|---------|
| `api_key` | — (required) | key the app must present |
| `hostname` | system hostname | name shown in the app |
| `sensor_name` | `"IR_REMOTE"` | UDP discovery type |
| `gpio_chip`, `pin` | — | ignored by this port (no hardware access) |
| `remotes` | — | ignored by this port (see [key tables](#key-tables)) |
| `transport` | `"wifi"` | `"ble"` falls back to Wi-Fi |
| `emulation` | `false` | must be `true` for this port |

## Key tables

The Python, Go and Rust nodes know two remotes out of the box; the
emulation of this port uses the FriendlyARM codes:

| Remote | NEC address | up | down | left | right | ok |
|--------|-------------|----|------|------|-------|----|
| FriendlyARM | `0x3B` (59) | `0x0D` (13) | `0x15` (21) | `0x10` (16) | `0x12` (18) | `0x11` (17) |
| LG TV | `0x04` (4) | `0x40` (64) | `0x41` (65) | `0x07` (7) | `0x06` (6) | `0x44` (68) |

### Adding your own remote

With the real sensor (Python, Go or Rust node) any NEC remote works:
keys that are in no table are still pushed, as `"key":"unknown"` with
their address and command, and logged by the node. Note the numbers of
the five keys you want and list the remote under `remotes` in
`config.json` (decimal values — JSON has no hex notation):

```json
"remotes": [
  { "name": "FriendlyARM", "address": 59, "up": 13, "down": 21, "left": 16, "right": 18, "ok": 17 },
  { "name": "LG TV", "address": 4, "up": 64, "down": 65, "left": 7, "right": 6, "ok": 68 },
  { "name": "My remote", "address": 128, "up": 26, "down": 27, "left": 4, "right": 6, "ok": 5 }
]
```

`remotes` replaces the built-in table there, so keep the two default
entries if you still want them. This port accepts the key but does not
use it — its emulated key events are fixed.

## Setup

Install Node.js ≥ 18 (see [`../bme680/README.md`](../bme680/README.md)),
then set up the node. The shared [`../common/`](../common) folder must be
deployed next to this node folder (like the Python nodes):

```bash
npm install
cp config.example.json config.json    # edit: api_key, set "emulation": true
```

## Emulation

Set `"emulation": true` in `config.json` to run the node without the
receiver hardware — it then cycles through up, right, down, left, ok on
the FriendlyARM remote, one key press per second. Works on any machine
(macOS/Windows included). This is the only mode this port supports (see
above).

## Usage

```bash
node sensor_node.js
```

> Only one Sensor Playground node can run per board at a time — all
> nodes share ports 9132/9133.

## Testing

```bash
websocat -H "X-Api-Key: your-sensor-api-key" ws://<ip>:9132
```

One `{"key": ...}` message arrives per second, cycling through the five
keys.

## Running as a Service

Use the systemd template from [`../bme680/README.md`](../bme680/README.md)
with the unit name `sensor-playground-ir_remote-node.service`.

## Deviations from the Python Node

- **Real hardware is not supported** — this port runs in emulation mode
  only. Decoding the receiver's output needs kernel-timestamped GPIO
  edge events, which Node.js cannot access (see above); the Python, Go
  and Rust nodes drive the real sensor. The `gpio_chip`, `pin` and
  `remotes` config keys are therefore ignored.
- BLE transport falls back to Wi-Fi (see above). The emulated key
  events and payloads match the other ports.
