# Infrared Receiver Node for Sensor Playground (Python)

Turns an ordinary infrared remote control into an input device for the
Sensor Playground app, on single-board computers with a
[Grove Infrared Receiver](https://wiki.seeedstudio.com/Grove-Infrared_Receiver/)
(38 kHz demodulating receiver on one digital pin). It is a *push* node: it
decodes NEC frames and pushes one JSON message per received key over a
**WebSocket** (`ws://`, port 9132, `X-Api-Key` checked on the handshake),
discovered via UDP broadcast on port 9133. Over BLE the node advertises the
Sensor Playground GATT service instead and sends each key as a notification.
In the app the direction keys move a block across the screen and OK changes
its color for a moment.

It is the Python/SoC counterpart of the ESP32 sketch in
`../../esp32/esp32_ir_remote/` and supports the same two transports
(Wi-Fi and BLE).

> **NEC only.** The ESP32 sketch uses the IRremote library and so decodes
> many protocols. This node carries its own small decoder (`nec_decoder.py`)
> for NEC, by far the most common one — it covers both built-in remotes. The
> pulses are timed via lgpio *alerts*, whose edge timestamps come from the
> kernel rather than from Python: a NEC bit is told apart by a difference of
> about one millisecond, which a Python polling loop cannot resolve. There
> is no extension-hat option: the Arduino-based hats are polled over I2C and
> cannot time the pulses.

## Protocol

```json
{"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}
```

| Field | Meaning |
|-------|---------|
| `key` | `up`, `down`, `left`, `right` or `ok` for the remotes in the key table, `unknown` for every other key |
| `repeat` | `true` for the repeat frames a remote sends while a key is held |
| `protocol` | Always `NEC` |
| `address` | Device address of the remote |
| `command` | Command code of the key |

A key press is an event, not a state: nothing is sent when a client connects.

## Key table

Two remotes are built in; `remotes` in `config.json` replaces the table:

| Remote | Address | Up | Down | Left | Right | OK |
|--------|---------|----|------|------|-------|----|
| FriendlyARM | `0x3B` | `0x0D` | `0x15` | `0x10` | `0x12` | `0x11` |
| LG TV | `0x04` | `0x40` | `0x41` | `0x07` | `0x06` | `0x44` |

### Adding your own remote

1. Start the node and press the keys. Every frame is printed, known or not:
   `unknown: address 0x04 command 0x40` (the app shows the same code under
   the play field).
2. Add an entry with the address and the five commands to `remotes`. Values
   may be numbers or hex strings (`"0x3B"`); leave out a key the remote does
   not have.

> **32-bit codes from older tools.** Many code lists print a key as one
> number, e.g. `0xDC23B04F`. That is address, inverted address, command,
> inverted command, each byte with its bits in reverse order: `0xDC` →
> `0x3B`, `0xB0` → `0x0D`.

## Supported Platforms

| Board | Notes |
|-------|-------|
| Raspberry Pi | `gpio_chip: 0`; the SIG pin is a plain GPIO |

### Wiring

| Pi Pin | Grove Pin |
|--------|-----------|
| 3.3V (Pin 1) | VCC (red) |
| GND (Pin 6) | GND (black) |
| GPIO 5 (Pin 29, `pin` in config) | SIG (yellow) |
| — | NC (white) |

> Power the module from 3.3V. It also runs on 5 V, but its output then
> swings to 5 V, which a Pi GPIO is not rated for.

## Software Setup

```bash
# Create virtual environment — --system-site-packages lets it see the
# system python3-lgpio, which cannot be pip-installed
sudo apt install python3-lgpio
python3 -m venv --system-site-packages venv
source venv/bin/activate

# Install dependencies
pip install -r requirements.txt

# Copy and edit configuration
cp config.example.json config.json
# Edit config.json: set api_key and the pin your receiver is wired to
```

## Configuration

| Key | Default | Meaning |
|-----|---------|---------|
| `api_key` | — | Shared key the app must present (min. 8 characters) |
| `hostname` | `""` | Name shown in the app; empty = system hostname |
| `sensor_name` | `IR_REMOTE` | Discovery type; leave as is so the app opens the remote screen |
| `pin` | `5` | BCM GPIO of the SIG line |
| `gpio_chip` | `0` | gpiochip number (`0` on Raspberry Pi) |
| `transport` | `wifi` | `wifi` (WebSocket + UDP discovery) or `ble` |
| `emulation` | `false` | Generate key presses without hardware |
| `remotes` | built-in table | Key table, see above |

## Transports

The transport is selected via `"transport"` in `config.json`:

Both transports import the shared `../common/` folder, so deploy it next
to this node folder.

- `"wifi"` (default) — WebSocket push server on port 9132 plus UDP
  discovery on port 9133.
- `"ble"` — BLE GATT server, identical protocol to the ESP32 sketches
  (see `../common/README.md` for the GATT contract, BlueZ prerequisites
  and testing). No UDP discovery; BLE advertising is the discovery. Only
  one BLE node can run per board.

## Emulation

Set `"emulation": true` in `config.json` to run the node without the
receiver — it then presses up, right, down, left and OK in turn, one key
per second, so the block in the app walks around a square and flashes
(works with both transports). Useful for testing the app against a node on
any machine.

## Usage

```bash
source venv/bin/activate
python3 sensor_node.py
```

## Testing

```bash
websocat -H "X-Api-Key: your-sensor-api-key" ws://<ip>:9132
```

Press keys on the remote; each frame prints as a JSON line. The decoder
has its own tests, which need no hardware:

```bash
python3 -m unittest test_nec_decoder
```

## Running as a Service (optional)

```ini
# /etc/systemd/system/sensor-playground-ir-remote.service
[Unit]
Description=Sensor Playground infrared receiver node
After=network-online.target

[Service]
WorkingDirectory=/home/pi/ir_remote
ExecStart=/home/pi/ir_remote/venv/bin/python3 sensor_node.py
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

For the BLE transport add `After=bluetooth.target` and run as
`User=root`.
