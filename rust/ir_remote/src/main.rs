//! Sensor Playground Sensor Node — Grove Infrared Receiver (Rust, push)
//!
//! A *push* node for the Grove Infrared Receiver, a 38 kHz remote-control
//! receiver on one digital GPIO pin. It decodes the NEC protocol and
//! pushes one JSON message per key event:
//!
//!     {"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}
//!
//! "key" is one of up, down, left, right, ok — or unknown for a key that
//! is in no key table (it is still pushed with its address/command, and
//! logged, so a new remote can be added to "remotes" in config.json).
//! "repeat" is true for the repeat codes a remote sends while a key is
//! held. Nothing is sent when a client connects — there is no state.
//!
//! The receiver's output idles HIGH and is LOW while it sees the IR
//! carrier. The pulse widths are timed via kernel-timestamped GPIO edge
//! events (character device, gpiocdev crate) — a NEC bit is a 562 µs or
//! a 1687 µs pause, far below the jitter of a userspace polling loop.
//!
//! - WebSocket server (ws://) on port 9132 + UDP discovery on port 9133
//!   (default), or
//! - BLE GATT server ("transport": "ble" in config.json), like the ESP32
//!   sketch (Linux only). Over BLE each key event arrives as a notify on
//!   the data characteristic; this is a pure push node, so there are no
//!   commands.
//!
//! Set "emulation": true in config.json to generate key events without
//! the sensor hardware (works with both transports).
//!
//! Usage:
//!     cp config.example.json config.json   # edit with your settings
//!     cargo run --release

mod gpio;
mod nec;

use common::{config, wifi, ws::WsPushServer, Payload};
use nec::{KeyEvent, Remote};
use serde::Deserialize;
use std::process::exit;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Emulation: one key event per second.
const EMULATION_INTERVAL: Duration = Duration::from_secs(1);
/// BLE: how often the event queue is drained into notifies.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const BLE_TICK_INTERVAL: Duration = Duration::from_millis(20);
/// Shorter bursts are noise (sunlight, fluorescent lamps) rather than
/// another remote's protocol — not worth a log line.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const MIN_LOGGED_BURST: usize = 10;

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Config {
    api_key: String,
    #[serde(default)]
    hostname: String,
    #[serde(default = "default_sensor_name")]
    sensor_name: String,
    #[serde(default = "default_gpio_chip")]
    gpio_chip: String,
    #[serde(default)]
    pin: Option<u32>,
    #[serde(default = "nec::default_remotes")]
    remotes: Vec<Remote>,
    #[serde(default = "default_transport")]
    transport: String,
    #[serde(default)]
    emulation: bool,
}

fn default_sensor_name() -> String {
    "IR_REMOTE".into()
}
fn default_gpio_chip() -> String {
    "/dev/gpiochip0".into()
}
fn default_transport() -> String {
    "wifi".into()
}

// -- Receivers ----------------------------------------------------------------

/// The emulation cycle — up, right, down, left, ok on the FriendlyARM
/// remote (address 0x3B) with its command codes.
const EMULATED_KEYS: [(&str, u32); 5] = [
    ("up", 0x0D),
    ("right", 0x12),
    ("down", 0x15),
    ("left", 0x10),
    ("ok", 0x11),
];

/// Prints each key press (not the repeats of a held key). An unknown key
/// is printed with its codes, ready for "remotes" in config.json.
fn log_event(event: &KeyEvent) {
    if event.repeat {
        return;
    }
    let (address, command) = (event.address, event.command);
    if event.key == "unknown" {
        println!(
            "Unknown key: NEC address {address} (0x{address:02X}), command {command} (0x{command:02X}) — add it to \"remotes\" in config.json"
        );
    } else {
        println!(
            "key: {} (NEC address 0x{address:02X}, command 0x{command:02X})",
            event.key
        );
    }
}

/// Starts the configured key event source on its own thread; the events
/// arrive as ready-to-send payloads on `events`.
fn start_receiver(cfg: &Config, events: Sender<Payload>) {
    if cfg.emulation {
        // One key press per second, without hardware.
        std::thread::spawn(move || {
            for (key, command) in EMULATED_KEYS.iter().cycle() {
                std::thread::sleep(EMULATION_INTERVAL);
                let event = KeyEvent {
                    key,
                    repeat: false,
                    address: 0x3B,
                    command: *command,
                };
                log_event(&event);
                if events.send(event.payload()).is_err() {
                    return;
                }
            }
        });
        return;
    }
    #[cfg(target_os = "linux")]
    {
        let Some(pin) = cfg.pin else {
            println!("Error: config.json: pin is required");
            exit(1);
        };
        println!("Initializing infrared receiver on GPIO {pin}...");
        let line = match gpio::IrLine::open(&cfg.gpio_chip, pin) {
            Ok(line) => line,
            Err(err) => {
                println!("Error: {err}");
                exit(1);
            }
        };
        for remote in &cfg.remotes {
            println!(
                "Remote: {} (NEC address 0x{:02X})",
                remote.name, remote.address
            );
        }
        let mut tracker = nec::KeyTracker::new(cfg.remotes.clone());
        std::thread::spawn(move || {
            line.run(|burst| {
                let result = nec::decode_nec(&burst.pulses);
                if result == nec::Nec::Invalid {
                    if burst.pulses.len() >= MIN_LOGGED_BURST {
                        println!(
                            "Ignored IR burst ({} pulses): not a valid NEC frame",
                            burst.pulses.len()
                        );
                    }
                    return;
                }
                if let Some(event) = tracker.handle(result, burst.start_ns) {
                    log_event(&event);
                    let _ = events.send(event.payload());
                }
            })
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        println!("Error: GPIO requires Linux (use \"emulation\": true elsewhere)");
        exit(1);
    }
}

// -- Main --------------------------------------------------------------------

fn main() {
    let cfg: Config = config::load_config();
    config::require_api_key(&cfg.api_key);
    let hostname = config::hostname_or(&cfg.hostname);
    let sensor_name: &'static str = Box::leak(cfg.sensor_name.clone().into_boxed_str());

    if cfg.emulation {
        println!("Emulation mode: generating IR remote key events without hardware");
    }
    let (sender, events): (Sender<Payload>, Receiver<Payload>) = mpsc::channel();
    start_receiver(&cfg, sender);

    if cfg.transport == "ble" {
        #[cfg(target_os = "linux")]
        {
            // Each tick forwards one queued key event as a notify.
            let result = common::ble::run_ble(
                sensor_name,
                cfg.api_key,
                common::ble::BleRole::Actuator {
                    tick: Box::new(move || events.try_recv().ok()),
                    interval: BLE_TICK_INTERVAL,
                    on_command: None,
                },
            );
            if let Err(err) = result {
                println!("Error: {err}");
                exit(1);
            }
            return;
        }
        #[cfg(not(target_os = "linux"))]
        {
            println!("Warning: BLE transport requires Linux, using wifi.");
        }
    }

    // Pure event node: nothing is sent when a client connects.
    let server = Arc::new(WsPushServer::new(
        cfg.api_key,
        |_send: &mut dyn FnMut(&Payload)| {},
        |_message: &str| {},
    ));

    {
        let hostname = hostname.clone();
        std::thread::spawn(move || {
            if let Err(err) =
                wifi::run_discovery_listener(sensor_name, &hostname, wifi::WS_PORT, None)
            {
                println!("UDP discovery failed: {err}");
            }
        });
    }

    // Event loop: pushes each key event as it is decoded.
    {
        let server = server.clone();
        std::thread::spawn(move || {
            for payload in events {
                server.broadcast(&payload);
            }
        });
    }

    if let Err(err) = server.listen_and_serve() {
        println!("Error: {err}");
        exit(1);
    }
}
