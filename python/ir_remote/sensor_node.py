"""
Sensor Playground Sensor Node — Grove Infrared Receiver (Python, push)

Turns an ordinary infrared remote control into an input device for the
Sensor Playground app, on single-board computers (Raspberry Pi & co.).
The Grove Infrared Receiver is a 38 kHz demodulating receiver on one
digital pin. The node decodes NEC frames and pushes one JSON message per
received frame:

    {"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}

    key      up | down | left | right | ok for the remotes in the key
             table (config "remotes"), "unknown" for every other key
    repeat   true for the repeat frames a remote sends while a key is held
    address  device address of the remote
    command  command code of the key

Unknown keys are pushed and printed too, so the codes of your own remote
can be read off and added to the key table. In the app the direction keys
move a block and OK changes its color for a moment. There is no state to
report: nothing is sent when a client connects, only when a key arrives.

The pulses are timed via lgpio *alerts*, whose edge timestamps come from
the kernel rather than from Python — a NEC bit is told apart by a
difference of about one millisecond, which a Python polling loop cannot
resolve. There is no extension-hat option: the Arduino-based hats are
polled over I2C and cannot time the pulses. The decoding itself lives in
nec_decoder.py.

- WebSocket server (ws://) on port 9132 + UDP discovery on port 9133
  (default), or
- BLE GATT server ("transport": "ble" in config.json), like the ESP32 sketch

Set "emulation": true in config.json to generate key presses without the
receiver hardware (works with both transports).

Usage:
    cp config.example.json config.json   # edit with your settings
    python3 sensor_node.py
"""

import asyncio
import socket
import sys
import time
from pathlib import Path


# The shared transports (Wi-Fi + BLE) live in the sibling folder.
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "common"))

import wifi_transport as wifi

from nec_decoder import DEFAULT_REMOTES, KEY_NAMES, KeyTracker, PulseCollector

# Emulation: one key per second, walking the block around a square.
EMULATION_INTERVAL = 1.0
EMULATION_KEYS = ("up", "right", "down", "left", "ok")

# -- Receivers ---------------------------------------------------------------


class IrReceiver:
    """Decodes the receiver output on a GPIO via lgpio alerts.

    `on_message` is called with one payload dict per received frame, from
    lgpio's callback thread.
    """

    def __init__(self, on_message, pin=5, gpio_chip=0, remotes=None):
        try:
            import lgpio
        except ImportError as e:
            # A raw ModuleNotFoundError here usually means the node runs
            # outside its venv, or the venv cannot see the system packages.
            raise RuntimeError(
                "lgpio is not installed. It ships as the system package "
                "python3-lgpio on Raspberry Pi OS — create this node's venv "
                "with --system-site-packages (see README, \"Setup\")."
            ) from e

        self._lgpio = lgpio
        self._on_message = on_message
        self._collector = PulseCollector()
        self._tracker = KeyTracker(remotes)
        self._handle = lgpio.gpiochip_open(gpio_chip)
        # The module drives its output both ways (idle high), so no pull
        # resistor is needed.
        lgpio.gpio_claim_alert(self._handle, pin, lgpio.BOTH_EDGES)
        self._callback = lgpio.callback(
            self._handle, pin, lgpio.BOTH_EDGES, self._on_edge
        )

    def _on_edge(self, chip, gpio, level, ticks):
        """Feeds one edge (kernel timestamp in ns) to the decoder."""
        if level not in (0, 1):
            return  # 2 is lgpio's watchdog timeout, not an edge
        decoded = self._collector.edge(level, ticks)
        message = self._tracker.message(decoded, ticks / 1e9)
        if message is not None:
            self._on_message(message)

    async def run(self):
        """Keeps the node alive; the work happens in the edge callback."""
        await asyncio.Event().wait()

    def close(self):
        self._callback.cancel()
        self._lgpio.gpiochip_close(self._handle)


class EmulatedIrReceiver:
    """Generates key presses without hardware.

    Presses up, right, down, left and OK in turn, one key per second, as
    if someone walked the block around a square with the first remote of
    the key table.
    """

    def __init__(self, on_message, remotes=None):
        self._on_message = on_message
        self._remote = (remotes or DEFAULT_REMOTES)[0]

    async def run(self):
        step = 0
        while True:
            key = EMULATION_KEYS[step % len(EMULATION_KEYS)]
            self._on_message(
                {
                    "key": key,
                    "repeat": False,
                    "protocol": "NEC",
                    "address": self._remote["address"],
                    "command": self._remote.get(key, 0),
                }
            )
            step += 1
            await asyncio.sleep(EMULATION_INTERVAL)

    def close(self):
        pass


def load_remotes(config):
    """Returns the key table: config "remotes", or the built-in defaults.

    Values may be JSON numbers or strings such as "0x3B", since JSON has
    no hexadecimal literals and remote codes are usually written in hex.
    """
    remotes = config.get("remotes")
    if not remotes:
        return DEFAULT_REMOTES
    table = []
    for entry in remotes:
        remote = {"name": entry.get("name", "")}
        for field in ("address",) + KEY_NAMES:
            value = entry.get(field)
            if value is None:
                continue
            remote[field] = int(value, 0) if isinstance(value, str) else value
        if "address" not in remote:
            raise ValueError(f"Remote {remote['name']!r} has no address")
        table.append(remote)
    return table


# -- Push loop ----------------------------------------------------------------

_api_key = ""


async def key_loop(make_receiver, publish):
    """Push every key message the receiver produces."""
    loop = asyncio.get_running_loop()
    queue = asyncio.Queue()

    def on_message(message):
        # Called from lgpio's callback thread (or from the emulation, which
        # is already on the loop — call_soon_threadsafe is fine for both).
        loop.call_soon_threadsafe(queue.put_nowait, message)

    receiver = make_receiver(on_message)
    worker = asyncio.ensure_future(receiver.run())
    try:
        while True:
            message = await queue.get()
            print(
                f"{message['key']}{' (repeat)' if message['repeat'] else ''}: "
                f"address 0x{message['address']:02X} "
                f"command 0x{message['command']:02X}"
            )
            await publish(message)
    finally:
        worker.cancel()
        receiver.close()


async def main_async(make_receiver):
    server = wifi.WsPushServer(_api_key)
    async with server.serve():
        await key_loop(make_receiver, server.broadcast)


async def main_ble(make_receiver, sensor_name, api_key):
    """Push keys over BLE instead of WebSocket (see ../common)."""
    import ble_transport

    transport = ble_transport.BleTransport(sensor_name, api_key)
    await transport.start()
    try:
        await key_loop(make_receiver, transport.publish)
    finally:
        await transport.stop()


# -- Main --------------------------------------------------------------------


def main():
    global _api_key

    config = wifi.load_config(Path(__file__).parent)
    _api_key = config["api_key"]
    hostname = config.get("hostname", "") or socket.gethostname()
    sensor_name = config.get("sensor_name", "IR_REMOTE")
    pin = config.get("pin", 5)
    gpio_chip = config.get("gpio_chip", 0)
    remotes = load_remotes(config)

    if config.get("emulation", False):
        print("Emulation mode: generating key presses without hardware")

        def make_receiver(on_message):
            return EmulatedIrReceiver(on_message, remotes=remotes)
    else:
        print(f"Initializing infrared receiver on GPIO {pin}...")

        def make_receiver(on_message):
            return IrReceiver(
                on_message, pin=pin, gpio_chip=gpio_chip, remotes=remotes
            )

    if config.get("transport", "wifi") == "ble":
        asyncio.run(main_ble(make_receiver, sensor_name, _api_key))
        return

    wifi.start_discovery_thread(sensor_name, hostname, wifi.WS_PORT)
    asyncio.run(main_async(make_receiver))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        print("Stopped.")
