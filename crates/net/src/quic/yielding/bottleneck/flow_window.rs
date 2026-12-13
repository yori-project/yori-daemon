//! What a simulated flow sends under: the yielding controller, through
//! its quinn adapter as quinn drives it, or an ordinary window (Reno's).

use super::super::Yielding;
use super::{MTU, PACKET};
use quinn::congestion::Controller as _;
use std::time::{Duration, Instant};

pub(super) enum FlowWindow {
    Yielding(Box<Yielding>),
    Reno { bytes: u64, threshold: u64, recovering_from: Instant },
}

impl FlowWindow {
    /// The yielding controller, aiming at `target`, from `start`.
    pub(super) fn yielding(target: Duration, start: Instant) -> FlowWindow {
        FlowWindow::Yielding(Box::new(Yielding::new(target, start, MTU)))
    }

    /// An ordinary window, from 10 packets in slow start.
    pub(super) fn ordinary(start: Instant) -> FlowWindow {
        FlowWindow::Reno { bytes: 10 * PACKET, threshold: u64::MAX, recovering_from: start }
    }

    pub(super) fn bytes(&self) -> u64 {
        match self {
            FlowWindow::Yielding(yielding) => yielding.window(),
            FlowWindow::Reno { bytes, .. } => *bytes,
        }
    }

    pub(super) fn acknowledged(&mut self, now: Instant, sent: Instant, smoothed: Duration) {
        match self {
            FlowWindow::Yielding(yielding) => {
                yielding.acknowledged(now.saturating_duration_since(sent), PACKET, false, smoothed)
            }
            FlowWindow::Reno { bytes, threshold, .. } if *bytes < *threshold => *bytes += PACKET,
            FlowWindow::Reno { bytes, .. } => *bytes += PACKET * PACKET / *bytes,
        }
    }

    pub(super) fn end_acks(&mut self, now: Instant, in_flight: u64) {
        if let FlowWindow::Yielding(yielding) = self {
            yielding.on_end_acks(now, in_flight, false, None);
        }
    }

    pub(super) fn lost(&mut self, now: Instant, sent: Instant) {
        match self {
            FlowWindow::Yielding(yielding) => yielding.on_congestion_event(now, sent, false, PACKET),
            FlowWindow::Reno { bytes, threshold, recovering_from } => {
                if sent <= *recovering_from {
                    return;
                }
                *recovering_from = now;
                *bytes = (*bytes / 2).max(2 * PACKET);
                *threshold = *bytes;
            }
        }
    }
}
