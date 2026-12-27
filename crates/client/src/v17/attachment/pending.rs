//! The events the app hasn't been handed yet, kept bounded.

use crate::Event;
use std::collections::VecDeque;

/// The most errors waiting for the app; older ones go first.
pub(super) const MAX_ERRORS: usize = 16;

/// Events the app hasn't been handed yet.
#[derive(Debug, Default)]
pub(super) struct Pending {
    events: VecDeque<Event>,
}

impl Pending {
    /// Queue `event`. Who drives, who watches, who looks and the size are state: one
    /// that comes while an earlier one of its kind waits, with no bytes
    /// between them, replaces it, and goes last (so a change of driver and
    /// size still says the driver first). A member asking to drive again
    /// while their ask waits is told once, and at most [`MAX_ERRORS`]
    /// errors wait, the latest.
    pub fn push(&mut self, event: Event) {
        if self.asked_already(&event) {
            return;
        }
        if matches!(event, Event::Error(_)) {
            self.make_room_for_an_error();
        }
        if let Some(k) = state_kind(&event) {
            self.drop_waiting_state(k);
        }
        self.events.push_back(event);
    }

    /// `event` is an ask to drive whose asker's ask waits already.
    fn asked_already(&self, event: &Event) -> bool {
        let Event::ControlRequested(by) = event else { return false };
        let asked = |e: &Event| matches!(e, Event::ControlRequested(m) if m.id == by.id);
        self.events.iter().any(asked)
    }

    /// The oldest error goes while [`MAX_ERRORS`] wait.
    fn make_room_for_an_error(&mut self) {
        let errors = self.events.iter().filter(|e| matches!(e, Event::Error(_))).count();
        if errors >= MAX_ERRORS
            && let Some(first) = self.events.iter().position(|e| matches!(e, Event::Error(_)))
        {
            self.events.remove(first);
        }
    }

    /// The state of `kind` waiting in the run of state at the end, with no
    /// bytes after it, goes: what comes now replaces it.
    fn drop_waiting_state(&mut self, kind: u8) {
        let run = self.events.iter().rev().take_while(|e| state_kind(e).is_some()).count();
        let start = self.events.len() - run;
        if let Some(i) = (start..self.events.len()).find(|&i| state_kind(&self.events[i]) == Some(kind)) {
            self.events.remove(i);
        }
    }

    pub(super) fn pop(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// Which kind of state `event` tells, if it tells state: who drives, who
/// watches, the size, who looks, who asks, or whether this connection leads.
fn state_kind(event: &Event) -> Option<u8> {
    match event {
        Event::Driver(_) => Some(0),
        Event::Watchers(_) => Some(1),
        Event::Looking(_) => Some(3),
        Event::Asking(_) => Some(4),
        Event::Lead(_) => Some(5),
        Event::MicBy(_) => Some(6),
        Event::MicRecording(_) => Some(7),
        Event::Size { .. } => Some(2),
        _ => None,
    }
}
