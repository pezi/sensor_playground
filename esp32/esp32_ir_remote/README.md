# ESP32 Infrared Receiver Node for Sensor Playground

Turns an ordinary infrared remote control into an input device for the
Sensor Playground app. The
[Grove Infrared Receiver](https://wiki.seeedstudio.com/Grove-Infrared_Receiver/)
is a 38 kHz demodulating receiver on one digital pin; this **push** node
decodes the frames and sends one message per received key. In the app the
direction keys move a block across the screen and OK changes its color for a
moment.

## Protocol

- **UDP Discovery (port 9133):** Responds to `SENSOR_TESTER` broadcasts with a
  JSON identity packet (`type: "IR_REMOTE"`, host, ip, `port: 9132`).
- **WebSocket (port 9132, `ws://`):** The client presents the shared
  `X-Api-Key` header on the handshake. The node then pushes one text message
  per received frame:

  ```json
  {"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}
  ```

| Field | Meaning |
|-------|---------|
| `key` | `up`, `down`, `left`, `right` or `ok` for the remotes in the key table, `unknown` for every other key |
| `repeat` | `true` for the repeat frames a remote sends while a key is held |
| `protocol` | Protocol name as decoded by IRremote (`NEC`, `Samsung`, `Sony`, …) |
| `address` | Device address of the remote |
| `command` | Command code of the key |

A key press is an event, not a state: nothing is sent when a client connects.
The payload is identical on the BLE transport, where each key arrives as one
notify.

## Key table

Two remotes are built in (`kRemotes` at the top of the sketch):

| Remote | Address | Up | Down | Left | Right | OK |
|--------|---------|----|------|------|-------|----|
| FriendlyARM | `0x3B` | `0x0D` | `0x15` | `0x10` | `0x12` | `0x11` |
| LG TV | `0x04` | `0x40` | `0x41` | `0x07` | `0x06` | `0x44` |

### Adding your own remote

1. Flash the node and open the Serial Monitor (115200 baud).
2. Press the keys. Every frame is printed, known or not:
   `{"key":"unknown","repeat":false,"protocol":"NEC","address":4,"command":64}`
   (the app shows the same code under the play field).
3. Add a row with the address and the five commands to `kRemotes`. A key the
   remote does not have is `-1`.

> **32-bit codes from older tools.** Older IRremote versions and many code
> lists print a key as one number, e.g. `0xDC23B04F`. That is address,
> inverted address, command, inverted command, each byte with its bits in
> reverse order. IRremote 4.x reports address and command separately and
> already bit-reversed: `0xDC` → `0x3B`, `0xB0` → `0x0D`.

## Transport (compile-time switch)

| `ACTIVE_TRANSPORT` | Behaviour |
|--------------------|-----------|
| `TRANSPORT_WIFI` | WebSocket server (9132) + UDP discovery (9133). |
| `TRANSPORT_BLE`  | BLE GATT service; the app writes the API key to the auth characteristic, then subscribes to the data characteristic. Each key is one notify. |

## Hardware

- **ESP32** (e.g., NodeMCU, DevKit v1)
- Grove Infrared Receiver
- An infrared remote control (38 kHz carrier, which nearly all are)

### Wiring

| ESP32 Pin | Grove Pin |
|-----------|-----------|
| 3.3V | VCC (red) |
| GND | GND (black) |
| `PIN_IR_RECEIVER` (default GPIO 4) | SIG (yellow) |
| — | NC (white) |

> Power the module from 3.3V. It also runs on 5 V, but its output then
> swings to 5 V, which an ESP32 input is not rated for.

## Software Requirements

1. **Arduino IDE** or **VSCode with PlatformIO**
2. **Board Support**: ESP32 by Espressif
3. **Libraries** (Library Manager):
   - `IRremote` by Armin Joachimsmeyer, version 4.x
   - `ArduinoJson` by Benoit Blanchon
   - `WebSockets` by Markus Sattler (links2004/arduinoWebSockets)

> Seeed's wiki uses IRLib2, which does not support the ESP32.

### Quick install (arduino-cli)

Instead of the manual IDE setup above, you can build and flash with
[arduino-cli](https://arduino.github.io/arduino-cli/) using the bundled
script:

```bash
./install.sh <serial-port> [WIFI|BLE]

# Examples
./install.sh /dev/cu.usbserial-0001        # BLE (default)
./install.sh /dev/cu.usbserial-0001 WIFI   # Wi-Fi
```

The script installs the ESP32 core and all required libraries, creates
`secrets.h` from `secrets.h.example` on the first run (edit it, then
re-run), compiles the sketch with
`-DACTIVE_TRANSPORT=TRANSPORT_<WIFI|BLE>`, and uploads it to the given
serial port. Watch the serial log afterwards with:

```bash
arduino-cli monitor -p <serial-port> --config baudrate=115200
```

## Configuration

1. Copy `secrets.h.example` to `secrets.h` and fill in WiFi + API key.
2. Set `PIN_IR_RECEIVER` if the signal wire is not on GPIO 4.

`secrets.h` is excluded from Git. This node has no HTTPS endpoint, so no TLS
certificate is needed.

## Testing

With [`websocat`](https://github.com/vi/websocat):

```bash
websocat -H='X-Api-Key: your-sensor-api-key' ws://<esp32-ip>:9132/
```

Press keys on the remote; each frame prints as a JSON line.

## Troubleshooting

| Symptom | Cause |
|---------|-------|
| Nothing is printed for any key | Wrong pin, or the module is not powered. Radio and Bluetooth remotes send no infrared at all. |
| Keys arrive as `unknown` | The remote is not in the key table — add it (see above). |
| The same key shows different addresses | Some remotes send the address bytes swapped or use a 16-bit address; the node matches both byte orders and the low byte. |
| Only works at close range | Stay within a few metres and point at the receiver; sunlight and some LED lamps add noise. |
