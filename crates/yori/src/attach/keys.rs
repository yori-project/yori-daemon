//! The person's keys: yori's own after `^]`, what goes to the program,
//! and the focus reports their terminal sends among them, which decide
//! what the window has seen of its agent.

use super::status::Status;
use yori_client::Attachment;

const PREFIX: u8 = 0x1d; // Ctrl-]
const HELP: &str = "^] t drive (or ask; again cancels) · ^] r hand back · ^] y hand over · ^] n not now · ^] d detach · ^] ^] sends ^]";

/// One of yori's own keys: Ctrl-] then a letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Detach,
    Take,
    Release,
    HandOver,
    NotNow,
    Help,
}

/// `bytes` as typed (`prefixed`: a `^]` came last before them, and is left
/// so for the next): what goes to the program, and yori's own keys, each
/// in order. `^] ^]` sends one `^]`; `^]` and anything not a key of
/// yori's says the keys.
pub(super) fn chords(bytes: &[u8], prefixed: &mut bool) -> (Vec<u8>, Vec<Action>) {
    let mut pass = Vec::with_capacity(bytes.len());
    let mut actions = Vec::new();
    for &b in bytes {
        if std::mem::take(prefixed) {
            match b {
                PREFIX => pass.push(PREFIX),
                b'd' => actions.push(Action::Detach),
                b't' => actions.push(Action::Take),
                b'r' => actions.push(Action::Release),
                b'y' => actions.push(Action::HandOver),
                b'n' => actions.push(Action::NotNow),
                _ => actions.push(Action::Help),
            }
        } else if b == PREFIX {
            *prefixed = true;
        } else {
            pass.push(b);
        }
    }
    (pass, actions)
}

/// Send `keys` to the terminal: the note it leaves, if any. Too much
/// queued for the daemon (a big paste over a slow link) waits for room,
/// holding up what reads the person's keys, so their terminal backs up
/// and nothing typed is lost. `machine`: what the note calls the
/// terminal's machine.
pub(super) async fn type_in(attachment: &Attachment, keys: Vec<u8>, machine: &str) -> Option<String> {
    match attachment.input_wait(keys).await {
        Ok(()) => None,
        // Not answering, and as much typed blind as it takes then.
        Err(yori_client::Error::KeysNotSent) => Some(format!("not connected to {machine}: keys not sent")),
        Err(e) => Some(e.to_string()),
    }
}

/// Ask the daemon for `action` on `attachment`, as `status` shows it: the
/// note it leaves, if any. Detaching is the caller's. The daemon decides
/// every one; what it refuses comes back as a note.
pub(super) fn act(status: &Status, attachment: &Attachment, action: Action) -> Option<String> {
    let asked = match action {
        Action::Detach => return None,
        // Asking already: `^] t` again cancels.
        Action::Take if status.presence.is_asking() => attachment.cancel_ask(),
        Action::Take => attachment.take(),
        // Back to whoever drove before, if they still watch and may drive,
        // else nobody drives: the daemon's to decide. An older one only stops
        // it.
        Action::Release => attachment.hand_back(),
        Action::HandOver | Action::NotNow if !status.presence.is_driving() => {
            return Some("you don't drive this".into());
        }
        Action::HandOver | Action::NotNow if status.presence.askers().is_empty() => {
            return Some("nobody asks to drive this".into());
        }
        Action::HandOver => attachment.give(status.presence.askers()[0].id),
        Action::NotNow => attachment.not_now(status.presence.askers()[0].id),
        Action::Help => return Some(HELP.into()),
    };
    asked.err().map(|e| e.to_string())
}

/// What a window has seen of its terminal's agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Seeing {
    /// The person's terminal has the focus, as its last focus report said
    /// (focused until one says otherwise).
    pub(super) focused: bool,
    /// The agent's turns, as its status last said; `None` while it has no
    /// record.
    pub(super) turns: Option<u64>,
    /// The highest turn told to the daemon.
    told: u64,
}

impl Seeing {
    pub(super) fn new() -> Seeing {
        Seeing { focused: true, turns: None, told: 0 }
    }

    /// The turn to tell the daemon this person has seen now, if any: once
    /// a turn, while focused.
    pub(super) fn next_seen(&mut self) -> Option<u64> {
        let turns = self.turns.filter(|t| self.focused && *t > self.told)?;
        self.told = turns;
        Some(turns)
    }
}

/// The focus reports (`CSI I`, gained; `CSI O`, lost) in `bytes` from the
/// person's terminal, taken out of them: what is left, and each report in
/// order. Only whole reports in one read are taken (a terminal writes one
/// at once).
pub(super) fn focus_reports(bytes: &[u8]) -> (Vec<u8>, Vec<bool>) {
    let mut rest = Vec::with_capacity(bytes.len());
    let mut reports = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match &bytes[i..] {
            [0x1b, b'[', b'I', ..] => reports.push(true),
            [0x1b, b'[', b'O', ..] => reports.push(false),
            _ => {
                rest.push(bytes[i]);
                i += 1;
                continue;
            }
        }
        i += 3;
    }
    (rest, reports)
}

#[cfg(test)]
mod tests;
