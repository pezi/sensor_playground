#!/usr/bin/env node
'use strict';
/*
 * Sensor Playground Sensor Node — Grove Infrared Receiver (Node.js, push)
 *
 * Implements the *push* variant of the Sensor Playground Sensor Interface
 * with a Grove Infrared Receiver, a 38 kHz remote-control receiver on
 * one digital GPIO pin. The node pushes one JSON message per key event:
 *
 *     {"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}
 *
 * "key" is one of up, down, left, right, ok (or unknown for a key that
 * is in no key table), "repeat" is true for the repeat codes a remote
 * sends while a key is held. Nothing is sent when a client connects —
 * there is no state.
 *
 * EMULATION ONLY. The NEC protocol is timing-critical: a bit is a 562 µs
 * (0) or 1687 µs (1) pause between two IR bursts, so the whole frame has
 * to be decoded from kernel edge timestamps — no Node.js GPIO path
 * delivers those timestamps (a JavaScript polling loop adds milliseconds
 * of jitter, more than the pulse difference). With "emulation": false
 * the node prints an error and exits; use the Python, Go or Rust node
 * for the real sensor.
 *
 * - WebSocket server (ws://) on port 9132 + UDP discovery on port 9133
 * - BLE is not supported in this port; "transport": "ble" falls back to
 *   the WebSocket with a warning (use the Python or Rust node for BLE).
 *
 * Usage:
 *     cp config.example.json config.json   # set "emulation": true
 *     node sensor_node.js
 */

const { loadConfig, hostnameOr } = require('../common/config');
const { WS_PORT, startDiscoveryListener } = require('../common/wifi');
const { startWsPushServer } = require('../common/ws_server');

// -- Emulated key events ------------------------------------------------------

const EMULATION_INTERVAL_MS = 1000; // one key event per second

/*
 * The emulation cycle — up, right, down, left, ok on the FriendlyARM
 * remote (NEC address 0x3B) with its command codes, as the other ports
 * emulate it.
 */
const EMULATED_ADDRESS = 0x3b;
const EMULATED_KEYS = [
  ['up', 0x0d],
  ['right', 0x12],
  ['down', 0x15],
  ['left', 0x10],
  ['ok', 0x11],
];

const hex = (value) => `0x${value.toString(16).toUpperCase().padStart(2, '0')}`;

/** Pushes one emulated key press per second. */
function startEmulationLoop(publish) {
  let next = 0;
  setInterval(() => {
    const [key, command] = EMULATED_KEYS[next];
    next = (next + 1) % EMULATED_KEYS.length;
    console.log(`key: ${key} (NEC address ${hex(EMULATED_ADDRESS)}, command ${hex(command)})`);
    publish({ key, repeat: false, protocol: 'NEC', address: EMULATED_ADDRESS, command });
  }, EMULATION_INTERVAL_MS);
}

// -- Main --------------------------------------------------------------------

function main() {
  const config = loadConfig(__dirname);
  const hostname = hostnameOr(config.hostname);
  const sensorName = config.sensor_name || 'IR_REMOTE';

  if (!config.emulation) {
    console.log(
      'Error: the Node.js port cannot decode the infrared receiver. A NEC bit\n' +
      'is a 562 µs or 1687 µs pause between two IR bursts, so the frame must be\n' +
      'decoded from kernel edge timestamps — no Node.js GPIO path delivers\n' +
      'those timestamps. Use the Python, Go or Rust node for the real sensor,\n' +
      'or set "emulation": true in config.json to serve generated key events.'
    );
    process.exit(1);
  }
  console.log('Emulation mode: generating IR remote key events without hardware');

  if ((config.transport || 'wifi') === 'ble') {
    console.log('Warning: BLE transport is not supported in the Node.js port, using wifi.');
  }

  // Pure event node: nothing is sent when a client connects.
  const { broadcast } = startWsPushServer(config.api_key, null, null);
  startDiscoveryListener(sensorName, hostname, WS_PORT, null);
  startEmulationLoop(broadcast);
}

main();
