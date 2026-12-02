//! NEC infrared protocol decoding and the remote key tables — pure logic
//! without any GPIO access, so it is unit-tested on any machine.
//!
//! One NEC transmission, as the receiver's output shows it (a "mark" is
//! the time the 38 kHz carrier is present, a "space" the pause after it):
//!
//!     leader   9000 µs mark + 4500 µs space
//!     32 bits  562 µs mark + 562 µs space (0) or 1687 µs space (1), LSB first
//!     stop     562 µs mark
//!
//! The four bytes are address, ~address, command, ~command. Extended NEC
//! replaces the inverted address by a second address byte (16-bit
//! address). While a key is held the remote sends a short repeat code
//! every ~108 ms instead of the full frame:
//!
//!     repeat   9000 µs mark + 2250 µs space + 562 µs mark

// Off Linux only the emulation runs; the decoder is then used by the
// tests alone.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use common::Payload;
use serde::Deserialize;
use serde_json::json;

// -- Timing -------------------------------------------------------------------

const LEADER_MARK_US: u32 = 9000;
const LEADER_SPACE_US: u32 = 4500;
const REPEAT_SPACE_US: u32 = 2250;
const BIT_MARK_US: u32 = 562;
const ZERO_SPACE_US: u32 = 562;
const ONE_SPACE_US: u32 = 1687;

/// Leader mark + leader space + 32 x (mark + space) + stop mark.
const FRAME_PULSES: usize = 2 + 2 * 32 + 1;
/// Leader mark + repeat space + stop mark.
const REPEAT_PULSES: usize = 3;

/// No space inside a frame is longer than the 4.5 ms leader space, so a
/// longer silence ends the burst.
pub const FRAME_GAP_NS: u64 = 15_000_000;
/// A held key repeats every ~108 ms; a repeat code only counts while the
/// previous frame or repeat is this recent.
const REPEAT_WINDOW_NS: u64 = 300_000_000;
/// Upper bound for one burst — more than any NEC frame needs, so a
/// chatty non-NEC remote cannot grow the buffer without limit.
const MAX_BURST_PULSES: usize = 128;

/// Whether a measured duration is within ±25 % of the nominal one. The
/// tolerance is generous because the receiver module stretches marks and
/// shortens spaces a little, and the edges are timestamped on a
/// non-realtime Raspberry Pi.
fn near(us: u32, nominal: u32) -> bool {
    let (us, nominal) = (us as u64, nominal as u64);
    us * 4 >= nominal * 3 && us * 4 <= nominal * 5
}

// -- Decoder ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nec {
    /// Full frame; the address is 8-bit, or 16-bit for extended NEC.
    Frame { address: u32, command: u32 },
    /// Repeat code of a held key.
    Repeat,
    /// Not NEC, or a corrupted frame.
    Invalid,
}

/// Decodes one burst: the pulse durations in microseconds, alternating
/// mark/space and starting with the leader mark.
pub fn decode_nec(pulses: &[u32]) -> Nec {
    if pulses.len() < REPEAT_PULSES || !near(pulses[0], LEADER_MARK_US) {
        return Nec::Invalid;
    }
    if near(pulses[1], REPEAT_SPACE_US) {
        return if near(pulses[2], BIT_MARK_US) {
            Nec::Repeat
        } else {
            Nec::Invalid
        };
    }
    if !near(pulses[1], LEADER_SPACE_US) || pulses.len() < FRAME_PULSES {
        return Nec::Invalid;
    }

    // 32 bits, LSB first within each of the four bytes.
    let mut data = [0u8; 4];
    for bit in 0..32 {
        let (mark, space) = (pulses[2 + 2 * bit], pulses[3 + 2 * bit]);
        if !near(mark, BIT_MARK_US) {
            return Nec::Invalid;
        }
        if near(space, ONE_SPACE_US) {
            data[bit / 8] |= 1 << (bit % 8);
        } else if !near(space, ZERO_SPACE_US) {
            return Nec::Invalid;
        }
    }
    if !near(pulses[FRAME_PULSES - 1], BIT_MARK_US) {
        return Nec::Invalid; // stop mark
    }
    if data[2] != !data[3] {
        return Nec::Invalid;
    }

    let mut address = data[0] as u32;
    if data[1] != !data[0] {
        address |= (data[1] as u32) << 8; // extended NEC: 16-bit address
    }
    Nec::Frame {
        address,
        command: data[2] as u32,
    }
}

// -- Burst collector ----------------------------------------------------------

/// One finished burst and the timestamp of its first edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Burst {
    pub pulses: Vec<u32>,
    pub start_ns: u64,
}

/// Turns the receiver's edge events into bursts of pulse durations for
/// `decode_nec`. A burst starts with a mark and ends with a silence
/// longer than `FRAME_GAP_NS`.
#[derive(Default)]
pub struct BurstCollector {
    collecting: bool,
    last_mark: bool, // the last edge started a mark
    last_ns: u64,
    start_ns: u64,
    pulses: Vec<u32>,
}

impl BurstCollector {
    /// Feeds one edge (`mark` = the carrier appeared) with its kernel
    /// timestamp. Returns the previous burst when this edge follows a gap.
    pub fn edge(&mut self, mark: bool, ts_ns: u64) -> Option<Burst> {
        let mut finished = None;
        if self.collecting && ts_ns.wrapping_sub(self.last_ns) > FRAME_GAP_NS {
            finished = self.flush();
        }
        if !self.collecting {
            if mark {
                self.start(ts_ns);
            }
            return finished;
        }
        if mark == self.last_mark {
            // Two edges of the same direction: one was lost, so the
            // durations no longer alternate — drop the burst.
            self.collecting = false;
            if mark {
                self.start(ts_ns);
            }
            return finished;
        }
        if self.pulses.len() < MAX_BURST_PULSES {
            self.pulses
                .push((ts_ns.wrapping_sub(self.last_ns) / 1000) as u32);
        }
        self.last_ns = ts_ns;
        self.last_mark = mark;
        finished
    }

    fn start(&mut self, ts_ns: u64) {
        self.collecting = true;
        self.last_mark = true;
        self.last_ns = ts_ns;
        self.start_ns = ts_ns;
        self.pulses.clear();
    }

    /// Whether a burst is in progress (the caller then waits for the next
    /// edge with the frame gap as timeout).
    pub fn collecting(&self) -> bool {
        self.collecting
    }

    /// Ends the burst in progress after a silence; None when there is
    /// none.
    pub fn flush(&mut self) -> Option<Burst> {
        if !self.collecting {
            return None;
        }
        self.collecting = false;
        if self.pulses.is_empty() {
            return None;
        }
        Some(Burst {
            pulses: std::mem::take(&mut self.pulses),
            start_ns: self.start_ns,
        })
    }
}

// -- Key tables ---------------------------------------------------------------

/// Maps the NEC codes of one remote control to the five keys. A key left
/// out of config.json (None) never matches.
#[derive(Debug, Clone, Deserialize)]
pub struct Remote {
    #[serde(default)]
    pub name: String,
    pub address: u32,
    #[serde(default)]
    pub up: Option<u32>,
    #[serde(default)]
    pub down: Option<u32>,
    #[serde(default)]
    pub left: Option<u32>,
    #[serde(default)]
    pub right: Option<u32>,
    #[serde(default)]
    pub ok: Option<u32>,
}

/// The built-in key table, used unless config.json brings its own
/// "remotes".
pub fn default_remotes() -> Vec<Remote> {
    vec![
        Remote {
            name: "FriendlyARM".into(),
            address: 0x3B,
            up: Some(0x0D),
            down: Some(0x15),
            left: Some(0x10),
            right: Some(0x12),
            ok: Some(0x11),
        },
        Remote {
            name: "LG TV".into(),
            address: 0x04,
            up: Some(0x40),
            down: Some(0x41),
            left: Some(0x07),
            right: Some(0x06),
            ok: Some(0x44),
        },
    ]
}

/// Accepts the configured address equal to the decoded one, to its
/// byte-swapped form, or to its low byte — so a 16-bit extended address
/// can be configured in either byte order or by its first byte alone.
pub fn address_matches(configured: u32, decoded: u32) -> bool {
    let swapped = (decoded >> 8 | decoded << 8) & 0xFFFF;
    configured == decoded || configured == swapped || configured == decoded & 0xFF
}

/// The key name for an address/command pair, or "unknown".
pub fn lookup_key(remotes: &[Remote], address: u32, command: u32) -> &'static str {
    for remote in remotes {
        if !address_matches(remote.address, address) {
            continue;
        }
        let keys = [
            ("up", remote.up),
            ("down", remote.down),
            ("left", remote.left),
            ("right", remote.right),
            ("ok", remote.ok),
        ];
        for (name, code) in keys {
            if code == Some(command) {
                return name;
            }
        }
    }
    "unknown"
}

// -- Key events ---------------------------------------------------------------

/// One key event, pushed as a JSON message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: &'static str,
    pub repeat: bool,
    pub address: u32,
    pub command: u32,
}

impl KeyEvent {
    pub fn payload(&self) -> Payload {
        let mut p = Payload::new();
        p.insert("key".into(), json!(self.key));
        p.insert("repeat".into(), json!(self.repeat));
        p.insert("protocol".into(), json!("NEC"));
        p.insert("address".into(), json!(self.address));
        p.insert("command".into(), json!(self.command));
        p
    }
}

/// Turns decoded bursts into key events and resolves repeat codes, which
/// carry no data of their own, to the last full frame.
pub struct KeyTracker {
    remotes: Vec<Remote>,
    last: Option<KeyEvent>,
    last_ns: u64, // start of the last frame or accepted repeat
}

impl KeyTracker {
    pub fn new(remotes: Vec<Remote>) -> Self {
        Self {
            remotes,
            last: None,
            last_ns: 0,
        }
    }

    /// The event to push for one decoded burst, or None — for an invalid
    /// burst, and for a repeat code without a full frame (or repeat) in
    /// the last 300 ms.
    pub fn handle(&mut self, result: Nec, ts_ns: u64) -> Option<KeyEvent> {
        match result {
            Nec::Frame { address, command } => {
                let event = KeyEvent {
                    key: lookup_key(&self.remotes, address, command),
                    repeat: false,
                    address,
                    command,
                };
                self.last = Some(event);
                self.last_ns = ts_ns;
                Some(event)
            }
            Nec::Repeat => {
                let last = self.last?;
                if ts_ns.wrapping_sub(self.last_ns) > REPEAT_WINDOW_NS {
                    return None;
                }
                self.last_ns = ts_ns;
                Some(KeyEvent {
                    repeat: true,
                    ..last
                })
            }
            Nec::Invalid => None,
        }
    }
}

// -- Tests --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// The pulse durations of one NEC frame from its four bytes (LSB
    /// first, as on the air).
    fn synth_frame(data: [u8; 4]) -> Vec<u32> {
        let mut pulses = vec![LEADER_MARK_US, LEADER_SPACE_US];
        for bit in 0..32 {
            let one = data[bit / 8] >> (bit % 8) & 1 == 1;
            pulses.push(BIT_MARK_US);
            pulses.push(if one { ONE_SPACE_US } else { ZERO_SPACE_US });
        }
        pulses.push(BIT_MARK_US); // stop mark
        pulses
    }

    /// A frame from the 32 bits in transmission order, written MSB first
    /// — the form most IR code lists use.
    fn synth_frame_msb(word: u32) -> Vec<u32> {
        let mut pulses = vec![LEADER_MARK_US, LEADER_SPACE_US];
        for bit in (0..32).rev() {
            let one = word >> bit & 1 == 1;
            pulses.push(BIT_MARK_US);
            pulses.push(if one { ONE_SPACE_US } else { ZERO_SPACE_US });
        }
        pulses.push(BIT_MARK_US);
        pulses
    }

    fn scaled(pulses: &[u32], percent: u32) -> Vec<u32> {
        pulses.iter().map(|us| us * percent / 100).collect()
    }

    /// FriendlyARM "up": address 0x3B, command 0x0D.
    const FRIENDLYARM_UP: [u8; 4] = [0x3B, 0xC4, 0x0D, 0xF2];
    const UP_FRAME: Nec = Nec::Frame {
        address: 0x3B,
        command: 0x0D,
    };

    #[test]
    fn decodes_friendlyarm_up() {
        let pulses = synth_frame(FRIENDLYARM_UP);
        assert_eq!(pulses.len(), FRAME_PULSES);
        // Cross-check: the same frame written MSB first is 0xDC23B04F.
        assert_eq!(pulses, synth_frame_msb(0xDC23_B04F));
        assert_eq!(decode_nec(&pulses), UP_FRAME);
        assert_eq!(lookup_key(&default_remotes(), 0x3B, 0x0D), "up");
    }

    /// The ±25 % tolerance: a uniformly stretched or compressed frame
    /// still decodes at ±20 %, but not at ±40 %.
    #[test]
    fn tolerance() {
        let pulses = synth_frame(FRIENDLYARM_UP);
        assert_eq!(decode_nec(&scaled(&pulses, 80)), UP_FRAME);
        assert_eq!(decode_nec(&scaled(&pulses, 120)), UP_FRAME);
        assert_eq!(decode_nec(&scaled(&pulses, 60)), Nec::Invalid);
        assert_eq!(decode_nec(&scaled(&pulses, 140)), Nec::Invalid);
    }

    #[test]
    fn decodes_repeat() {
        assert_eq!(decode_nec(&[9000, 2250, 562]), Nec::Repeat);
        assert_eq!(decode_nec(&[9100, 2180, 610]), Nec::Repeat); // real-world timing
    }

    #[test]
    fn rejects_corrupted_frames() {
        let good = synth_frame(FRIENDLYARM_UP);

        // Command bit 1: 0 -> 1, inverse byte unchanged.
        let mut flipped = good.clone();
        flipped[3 + 2 * 17] = ONE_SPACE_US;
        assert_eq!(decode_nec(&flipped), Nec::Invalid);

        // A bit space that is neither a 0 nor a 1.
        let mut bad_space = good.clone();
        bad_space[3 + 2 * 5] = 1100;
        assert_eq!(decode_nec(&bad_space), Nec::Invalid);

        // A bit mark that is too long.
        let mut bad_mark = good.clone();
        bad_mark[2 + 2 * 9] = 1200;
        assert_eq!(decode_nec(&bad_mark), Nec::Invalid);

        assert_eq!(decode_nec(&good[..40]), Nec::Invalid); // truncated
        assert_eq!(decode_nec(&good[..FRAME_PULSES - 1]), Nec::Invalid); // no stop mark

        let mut bad_leader = good.clone();
        bad_leader[0] = 4500;
        assert_eq!(decode_nec(&bad_leader), Nec::Invalid);
        let mut bad_leader_space = good.clone();
        bad_leader_space[1] = 9000;
        assert_eq!(decode_nec(&bad_leader_space), Nec::Invalid);

        assert_eq!(decode_nec(&[9000, 2250]), Nec::Invalid); // repeat without stop mark
        assert_eq!(decode_nec(&[]), Nec::Invalid);
    }

    /// Extended NEC: the second byte is not the inverse of the first, so
    /// both form a 16-bit address — which matches a configured address in
    /// either byte order, or its low byte alone.
    #[test]
    fn extended_address() {
        assert_eq!(
            decode_nec(&synth_frame([0x04, 0x12, 0x44, 0xBB])),
            Nec::Frame {
                address: 0x1204,
                command: 0x44
            }
        );
        for configured in [0x1204, 0x0412, 0x04] {
            assert!(address_matches(configured, 0x1204), "{configured:#06X}");
        }
        for configured in [0x12, 0x3B, 0x1205] {
            assert!(!address_matches(configured, 0x1204), "{configured:#06X}");
        }
        // LG TV by low byte.
        assert_eq!(lookup_key(&default_remotes(), 0x1204, 0x44), "ok");
    }

    #[test]
    fn key_tables() {
        let remotes = default_remotes();
        let cases = [
            (0x3B, 0x0D, "up"),
            (0x3B, 0x15, "down"),
            (0x3B, 0x10, "left"),
            (0x3B, 0x12, "right"),
            (0x3B, 0x11, "ok"),
            (0x04, 0x40, "up"),
            (0x04, 0x41, "down"),
            (0x04, 0x07, "left"),
            (0x04, 0x06, "right"),
            (0x04, 0x44, "ok"),
            (0x3B, 0x40, "unknown"), // LG command on the FriendlyARM address
            (0x04, 0x0D, "unknown"), // and vice versa
            (0x55, 0x0D, "unknown"), // foreign remote
        ];
        for (address, command, want) in cases {
            assert_eq!(
                lookup_key(&remotes, address, command),
                want,
                "{address:#04X} {command:#04X}"
            );
        }
    }

    /// "remotes" entries from config.json; a key left out never matches
    /// (not even command 0).
    #[test]
    fn remotes_from_config() {
        let remotes: Vec<Remote> = serde_json::from_str(
            r#"[{"name": "Mine", "address": 128, "up": 1, "down": 2, "left": 3, "right": 4, "ok": 5},
                {"name": "Partial", "address": 16, "up": 1}]"#,
        )
        .unwrap();
        assert_eq!(lookup_key(&remotes, 128, 5), "ok");
        assert_eq!(lookup_key(&remotes, 16, 1), "up");
        assert_eq!(lookup_key(&remotes, 16, 0), "unknown");
        assert_eq!(lookup_key(&remotes, 0x3B, 0x0D), "unknown");
    }

    /// Repeat codes carry the last full frame, and only while it is
    /// recent.
    #[test]
    fn repeat_tracking() {
        const MS: u64 = 1_000_000;
        let mut tracker = KeyTracker::new(default_remotes());

        assert_eq!(tracker.handle(Nec::Repeat, 1000 * MS), None); // no frame yet
        assert_eq!(tracker.handle(Nec::Invalid, 1050 * MS), None);

        let up = KeyEvent {
            key: "up",
            repeat: false,
            address: 0x3B,
            command: 0x0D,
        };
        let up_repeat = KeyEvent { repeat: true, ..up };
        assert_eq!(tracker.handle(UP_FRAME, 2000 * MS), Some(up));
        // A held key: repeats every 108 ms keep the window open.
        for i in 1..=5 {
            assert_eq!(
                tracker.handle(Nec::Repeat, (2000 + 108 * i) * MS),
                Some(up_repeat)
            );
        }
        // 300 ms after the last repeat is still inside the window, later
        // is not — and a dropped repeat does not reopen the window.
        assert_eq!(
            tracker.handle(Nec::Repeat, (2540 + 300) * MS),
            Some(up_repeat)
        );
        assert_eq!(tracker.handle(Nec::Repeat, (2840 + 301) * MS), None);
        assert_eq!(tracker.handle(Nec::Repeat, (3141 + 108) * MS), None);

        // Unknown keys are still events.
        let frame = Nec::Frame {
            address: 0x55,
            command: 0x99,
        };
        assert_eq!(
            tracker.handle(frame, 5000 * MS),
            Some(KeyEvent {
                key: "unknown",
                repeat: false,
                address: 0x55,
                command: 0x99
            })
        );
    }

    /// Turns pulse durations back into edge events starting at
    /// `start_ns`; returns the bursts the collector finished meanwhile
    /// and the timestamp of the last edge.
    fn feed(c: &mut BurstCollector, pulses: &[u32], start_ns: u64) -> (Vec<Burst>, u64) {
        let mut finished = Vec::new();
        let (mut ts, mut mark) = (start_ns, true);
        finished.extend(c.edge(mark, ts));
        for us in pulses {
            ts += *us as u64 * 1000;
            mark = !mark;
            finished.extend(c.edge(mark, ts));
        }
        (finished, ts)
    }

    /// The collector splits the edge stream into bursts at gaps > 15 ms —
    /// either seen as the next burst's first edge or as a read timeout
    /// (flush).
    #[test]
    fn burst_collector() {
        let mut c = BurstCollector::default();
        let frame = synth_frame(FRIENDLYARM_UP);
        let repeat = vec![9000, 2250, 562];

        // A space edge while idle does not start a burst.
        assert_eq!(c.edge(false, 500), None);
        assert!(!c.collecting());

        let (finished, end) = feed(&mut c, &frame, 1_000_000);
        assert!(finished.is_empty() && c.collecting());

        // The repeat code starts ~40 ms later: its first edge ends the frame.
        let repeat_start = end + 40_000_000;
        let (finished, _) = feed(&mut c, &repeat, repeat_start);
        assert_eq!(
            finished,
            vec![Burst {
                pulses: frame.clone(),
                start_ns: 1_000_000
            }]
        );
        assert_eq!(decode_nec(&finished[0].pulses), UP_FRAME);

        // Silence: the read times out and the repeat burst is flushed.
        assert_eq!(
            c.flush(),
            Some(Burst {
                pulses: repeat,
                start_ns: repeat_start
            })
        );
        assert!(!c.collecting());
        assert_eq!(c.flush(), None);

        // A lost edge (two space edges in a row) drops the burst.
        c.edge(true, 0);
        c.edge(false, 9_000_000);
        c.edge(false, 9_500_000);
        assert!(!c.collecting());
    }

    /// The wire format.
    #[test]
    fn payload_format() {
        let event = KeyEvent {
            key: "up",
            repeat: false,
            address: 59,
            command: 13,
        };
        assert_eq!(
            serde_json::Value::Object(event.payload()),
            serde_json::json!({"key": "up", "repeat": false, "protocol": "NEC", "address": 59, "command": 13})
        );
    }
}
