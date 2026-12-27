//! What a channel is sent besides output: its catch-up (the latest redraw,
//! then history within its time), a subscription's events in order, and the
//! messages that say how a program ended or that input is taken again.

use crate::credit::Credit;
use crate::events::{Events, Next};
use crate::terminal;
use crate::terminal::{Ending, Event, Resync, Terminal};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch};
use yori_proto::{self as proto, ServerMsg};

/// The most time history may take to go: a link too slow
/// to take it in this long is sent the rest no more, so its pane shows its
/// screen. The biggest takes about 1.2 s at 150 ms each way (a round trip for
/// each MiB of credit); most are far smaller.
const HISTORY_WITHIN: Duration = Duration::from_secs(10);

/// Send `bytes` of history on `channel` as `History` pieces of at most
/// [`proto::HISTORY_PIECE`], each once it fits in the credit left (so a
/// slow link takes it at its own pace), the last one saying so. Past
/// [`HISTORY_WITHIN`] the rest is left out, and an empty last piece ends
/// it, sent whatever the credit (as a redraw is), as it is when there is
/// no history at all. Whether the connection is still there.
pub(crate) async fn send_history(
    bytes: Bytes,
    credit: &Credit,
    returned: &mut watch::Receiver<u64>,
    channel: u16,
    out: &mpsc::Sender<(u16, ServerMsg)>,
) -> bool {
    let deadline = tokio::time::Instant::now() + HISTORY_WITHIN;
    let mut at = 0;
    'pieces: while at < bytes.len() {
        let end = (at + proto::HISTORY_PIECE).min(bytes.len());
        let piece = bytes.slice(at..end);
        loop {
            // Seen before it looks, as in `forward`.
            returned.borrow_and_update();
            if credit.take(proto::credit_for(piece.len())) {
                break;
            }
            match tokio::time::timeout_at(deadline, returned.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return false,
                Err(_) => break 'pieces,
            }
        }
        let last = end == bytes.len();
        if out.send((channel, ServerMsg::History { bytes: piece, last })).await.is_err() {
            return false;
        }
        if last {
            return true;
        }
        at = end;
    }
    credit.take_whole(proto::credit_for(0));
    out.send((channel, ServerMsg::History { bytes: Bytes::new(), last: true })).await.is_ok()
}

/// Who a terminal channel forwards to, and which optional terminal messages
/// their client's capabilities opt into.
#[derive(Clone, Copy)]
pub(crate) struct Member {
    pub(crate) id: u64,
    pub(crate) person: terminal::Person,
    pub(crate) input_mode: bool,
    pub(crate) initial_mode: Option<yori_proto::InputMode>,
    pub(crate) mic: bool,
    pub(crate) initial_mic_recording: bool,
}

/// Catch a channel up: the latest redraw (or why it can't be sent), then
/// who is here and the size (the presences it missed were dropped too).
/// Returns the events after that redraw, and how the program ended if it
/// has (whose event may have been among those dropped); `None` if the
/// connection is gone.
pub(crate) async fn catch_up(
    terminal: &Terminal,
    member: Member,
    credit: &Credit,
    channel: u16,
    out: &mpsc::Sender<(u16, ServerMsg)>,
) -> Option<(broadcast::Receiver<Event>, Option<Event>)> {
    // One that no longer watches it (taken private) is caught up no more.
    let Resync { screen, presence, approximate, ended, agent, input_mode, mic_recording, events } =
        terminal.resync(member.id)?;
    let mut msgs = match screen {
        Ok(screen) => {
            credit.take_whole(proto::credit_for(screen.len()));
            vec![ServerMsg::Screen(screen)]
        }
        Err(e) => vec![ServerMsg::Error { id: None, message: e.to_string() }],
    };
    if approximate {
        msgs.push(ServerMsg::ScreenApproximate);
    }
    msgs.push(ServerMsg::Presence(presence.to(member.id, member.person)));
    if let Some(agent) = agent {
        msgs.push(ServerMsg::AgentStatus(agent));
    }
    if member.input_mode {
        msgs.push(ServerMsg::InputMode(input_mode));
    }
    if member.mic && mic_recording {
        msgs.push(ServerMsg::MicRecording { recording: true });
    }
    for msg in msgs {
        out.send((channel, msg)).await.ok()?;
    }
    Some((events, ended.map(Ending::event)))
}

/// Send a subscription's events on channel 0 as they come, in order: a
/// fresh snapshot after `Missed` when its queue overflowed (the client was
/// too slow to take them). Ends when the subscription is replaced or the
/// connection closes.
pub(crate) async fn send_events(
    events: Arc<Events>,
    conn: u64,
    wake: Arc<tokio::sync::Notify>,
    out: mpsc::Sender<(u16, ServerMsg)>,
) {
    loop {
        let msgs = match events.next(conn, &wake) {
            Next::Gone => return,
            Next::Wait => {
                wake.notified().await;
                continue;
            }
            Next::Missed { epoch, seq, sessions, pins } => {
                vec![ServerMsg::Missed, ServerMsg::Snapshot { id: None, epoch, seq, sessions, pins }]
            }
            Next::Events(list) => list.into_iter().map(|(seq, change)| ServerMsg::Event { seq, change }).collect(),
            Next::Access => vec![ServerMsg::AccessChanged],
            Next::History(added) => {
                added.into_iter().map(|(session, entry)| ServerMsg::HistoryAdded { session, entry }).collect()
            }
        };
        for msg in msgs {
            if out.send((0, msg)).await.is_err() {
                return;
            }
        }
    }
}

/// What a channel is told when its program ends: `Exited`, or `Lost`.
/// How an ask ended, as connection person `me` is told it: a "Not now"
/// with who said it.
pub(crate) fn said_by(
    outcome: proto::AskOutcome,
    said: Option<terminal::Who>,
    me: terminal::Person,
) -> proto::AskOutcome {
    match (outcome, said) {
        (proto::AskOutcome::TurnedDown { .. }, Some(who)) => proto::AskOutcome::TurnedDown { by: Some(who.told(me)) },
        (outcome, _) => outcome,
    }
}

pub(crate) fn end_message(how: Event) -> ServerMsg {
    match how {
        Event::Lost => ServerMsg::Lost,
        Event::Exited { code } => ServerMsg::Exited { code },
        _ => ServerMsg::Exited { code: None },
    }
}
