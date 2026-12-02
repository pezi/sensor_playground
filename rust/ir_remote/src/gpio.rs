//! Edge-event input for the Grove Infrared Receiver via the GPIO
//! character device (/dev/gpiochipN, gpiocdev crate). The receiver's
//! output idles HIGH and is LOW while it sees the 38 kHz carrier; the
//! line is requested active-low (with the internal pull-up, so it idles
//! defined), which makes a rising event the start of a mark. The pulse
//! widths come from the kernel's edge timestamps: a NEC bit is a 562 µs
//! or a 1687 µs pause, far below the jitter of a userspace polling loop.

#![cfg(target_os = "linux")]

use crate::nec::{Burst, BurstCollector, FRAME_GAP_NS};
use gpiocdev::line::{Bias, EdgeDetection, EdgeKind};
use gpiocdev::Request;
use std::time::Duration;

/// Wait this long for the next edge while idle (only bounds the loop).
const IDLE_TIMEOUT: Duration = Duration::from_secs(1);
/// Kernel-side event queue: room for a whole NEC frame (68 edges) plus
/// the repeat codes that follow, should the reader be scheduled late.
const EVENT_BUFFER_SIZE: u32 = 256;

pub struct IrLine {
    req: Request,
}

impl IrLine {
    /// Request the receiver's line as an active-low edge-event input.
    pub fn open(chip: &str, offset: u32) -> Result<Self, String> {
        let mut builder = Request::builder();
        builder
            .on_chip(chip)
            .with_consumer("sensor-playground-ir")
            .with_kernel_event_buffer_size(EVENT_BUFFER_SIZE)
            .with_line(offset)
            .as_input()
            .as_active_low()
            .with_bias(Bias::PullUp)
            .with_edge_detection(EdgeDetection::BothEdges);
        let req = builder
            .request()
            .map_err(|e| format!("requesting GPIO line {offset} on {chip}: {e}"))?;
        Ok(Self { req })
    }

    /// Reads edge events forever and hands each finished burst (the pulse
    /// durations between two silences) to `on_burst`.
    pub fn run(&self, mut on_burst: impl FnMut(Burst)) -> ! {
        let mut collector = BurstCollector::default();
        loop {
            let timeout = if collector.collecting() {
                Duration::from_nanos(FRAME_GAP_NS)
            } else {
                IDLE_TIMEOUT
            };
            let finished = match self.next_edge(timeout) {
                Ok(Some((mark, ts_ns))) => collector.edge(mark, ts_ns),
                Ok(None) => collector.flush(), // silence: the burst is complete
                Err(err) => {
                    println!("GPIO read failed: {err}");
                    std::thread::sleep(Duration::from_secs(1));
                    None
                }
            };
            if let Some(burst) = finished {
                on_burst(burst);
            }
        }
    }

    /// The next edge as (mark started, kernel timestamp), or None on
    /// timeout.
    fn next_edge(&self, timeout: Duration) -> Result<Option<(bool, u64)>, String> {
        let err = |e: gpiocdev::Error| e.to_string();
        if !self.req.wait_edge_event(timeout).map_err(err)? {
            return Ok(None);
        }
        let event = self.req.read_edge_event().map_err(err)?;
        Ok(Some((
            matches!(event.kind, EdgeKind::Rising),
            event.timestamp_ns,
        )))
    }
}
