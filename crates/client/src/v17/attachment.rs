//! One attached terminal on a channel of its own: its
//! messages turned into [`Event`]s, the app's calls into messages, credit
//! granted back for what the app fed its screen, and attaching again by
//! itself when the daemon restarts: the app sees
//! `Reconnecting`, then the terminal's size and a `Redraw`.
//!
//! Each attachment has a task of its own, which always takes what the
//! connection's reader hands it, so it never holds up another channel. It
//! keeps what the app hasn't read yet; the bytes there are bounded by the
//! channel's credit (the daemon sends no more until the app has fed them),
//! and who drives, who watches and the size are kept only as the latest
//! while the app hasn't read them, so nothing else grows.

mod channel;
mod credit;
mod mapper;
mod pending;
mod running;

pub(crate) use credit::Fed;
pub(crate) use mapper::{control_move, person};
pub(crate) use running::open;

use super::link::Link;
use crate::{Event, MemberId, Size};
use bytes::{Bytes, BytesMut};
use credit::Owed;
use pending::Pending;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::mpsc;
use yori_proto as proto;

/// How many events wait in the channel to the app; more wait in the
/// attachment's task (see the module's docs).
pub(crate) const EVENTS: usize = 256;

/// The most keys one `Input` message carries when inputs typed while the
/// machine isn't answering are merged into it: an input bigger
/// than this goes whole, alone.
pub(crate) const MERGED_INPUT: usize = 8 << 10;

/// The keys a terminal takes as a signal (Ctrl-C, Ctrl-\, Ctrl-Z): its
/// line discipline throws away what came after one in the same write, so
/// nothing typed after one is merged into its message.
const SIGNAL_KEYS: [u8; 3] = [0x03, 0x1c, 0x1a];

/// Keys waiting to go to the terminal, in order, merged into as few
/// `Input` messages as keep each at most [`MERGED_INPUT`] (an input
/// bigger than that is never cut, nor merged with another), a message
/// ending after a signal key.
#[derive(Debug, Default)]
pub(crate) struct Keys {
    messages: VecDeque<BytesMut>,
    /// The last message takes no more (it ends with a signal key's input).
    ended: bool,
}

impl Keys {
    /// `bytes` more, after the rest.
    pub fn push(&mut self, bytes: &[u8]) {
        match self.messages.back_mut() {
            Some(last) if !self.ended && last.len() + bytes.len() <= MERGED_INPUT => last.extend_from_slice(bytes),
            _ => self.messages.push_back(BytesMut::from(bytes)),
        }
        self.ended = bytes.iter().any(|b| SIGNAL_KEYS.contains(b));
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Every message, to send now.
    pub fn all(&mut self) -> Vec<Bytes> {
        self.ended = false;
        self.messages.drain(..).map(BytesMut::freeze).collect()
    }

    /// The messages more keys can't go into: all but the last, unless it
    /// is full or ended too.
    pub fn full(&mut self) -> Vec<Bytes> {
        let open = !self.ended && self.messages.back().is_some_and(|last| last.len() < MERGED_INPUT);
        if !open {
            self.ended = false;
        }
        let n = self.messages.len() - usize::from(open);
        self.messages.drain(..n).map(BytesMut::freeze).collect()
    }
}

/// What the app asks of an attachment.
#[derive(Debug)]
pub(crate) enum Command {
    Input(Bytes),
    Resize(Size),
    Take,
    /// Ask, never take (the `drive.ask` action).
    AskOnly,
    CancelAsk,
    NotNow(MemberId),
    HandBack,
    Give(MemberId),
    /// Whether this client's person looks at the terminal now.
    Look(bool),
    /// This client's person has seen the terminal's agent up to this turn.
    Seen(u64),
    /// Request microphone pass-through on this terminal's channel.
    MicStart(tokio::sync::oneshot::Sender<Result<yori_proto::mic::MicStarted, crate::Error>>),
    /// Stop passing microphone audio on this terminal's channel.
    MicStop,
    /// Send one encoded microphone audio frame on a local Unix socket / in-process channel.
    MicAudio(yori_proto::mic::MicAudio),
    /// Detach, and say so once the daemon has closed the channel
    /// ([`CLOSED_WAIT`] at most): a process about to exit.
    Close(tokio::sync::oneshot::Sender<()>),
}

/// How long [`Command::Close`] waits for the daemon's `Closed`: a detach
/// that hung up without one would be a connection dropped.
pub(crate) const CLOSED_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// What a call needing [`Feature::Asks`](crate::Feature::Asks) says to a daemon without it.
const OLD_DAEMON: &str = "this machine's yori is too old to turn down or cancel an ask: update it";

/// How long a change of what this client looks at must stay before it is
/// said: a person moving through panes says only where they
/// stop.
pub(crate) const LOOK_SETTLES: std::time::Duration = std::time::Duration::from_millis(150);

/// The channel an attachment has open, and what it was attached as there,
/// shared with the app's side.
#[derive(Default)]
pub(crate) struct Open(std::sync::Mutex<Option<(Arc<Link>, String)>>);

impl Open {
    fn set(&self, open: Option<(&Arc<Link>, &str)>) {
        *self.0.lock().unwrap() = open.map(|(link, key)| (link.clone(), key.to_string()));
    }

    /// The app dropped the attachment: its channel is closing.
    pub fn closing(&self) {
        if let Some((link, key)) = self.0.lock().unwrap().take() {
            link.mark_closing(&key);
        }
    }

    /// The channel closed: whatever marked it closing is done.
    fn closed(&self) {
        if let Some((link, key)) = self.0.lock().unwrap().take() {
            link.closed(&key);
        }
    }
}

/// A running attachment's ends, for [`crate::Attachment`].
pub(crate) struct Opened {
    pub events: mpsc::Receiver<Event>,
    pub commands: mpsc::Sender<Command>,
    pub fed: Arc<Fed>,
    pub open: Arc<Open>,
}

/// What a terminal attached as `key` is attached again as, after its
/// connection ends: by its id, so never another that took its name.
/// From a daemon of 22, the id `Attached` named (`named`), whatever
/// any list says. From an older one: one attached by its id (the app's panes,
/// always) keeps it, since the list may not have caught up and could name
/// another, removed, terminal at its address; one attached by its address
/// (`yori attach pair`) takes the id the list gives a running terminal at the
/// address `Attached` gave (`listed`), else keeps the address (an ended one
/// there is no reason to attach again: its own end comes next).
fn again_as(key: &str, named: Option<u64>, listed: impl FnOnce() -> Option<String>) -> String {
    match (named, proto::parse_id(key)) {
        (Some(id), _) => proto::id_address(id),
        (None, Some(_)) => key.to_string(),
        (None, None) => listed().unwrap_or_else(|| key.to_string()),
    }
}

/// Queue `event` for the app; and the credit its bytes cost at once.
fn queue(owed: &mut Owed, pending: &mut Pending, event: Event) -> u64 {
    let now = match &event {
        Event::Redraw(bytes) | Event::Output(bytes) | Event::History(bytes) => owed.sent(bytes.len()),
        _ => 0,
    };
    pending.push(event);
    now
}

#[cfg(test)]
mod tests;
