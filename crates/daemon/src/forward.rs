//! A terminal's events passed on to one channel within its credit: output,
//! a redraw when it fell behind, and what control, asks and presence say.

use crate::catch_up::{catch_up, end_message, said_by, send_history, taken_again};
use crate::credit::Credit;
use crate::events::Events;
use crate::terminal;
use crate::terminal::{Event, Terminal, unreachable_why};
use crate::test_hooks;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};
use yori_proto::{self as proto, ServerMsg};

/// Pass a terminal's events on to one channel (`channel`, of member `me`),
/// within the channel's credit. Output that doesn't fit in
/// the credit left isn't sent: the channel is **behind**, and everything of
/// the screen's is dropped for it (output and presences) until the client
/// has granted back all it was sent. Then it gets the latest redraw (the
/// one shared at that state of the screen, sent whole), who is here, and
/// live output: never what it missed. A channel that falls behind the
/// terminal's events (its connection is slow to take them) is treated the
/// same way. Notices that aren't the screen's (a request for control, the
/// terminal unreachable) still go while behind. A program that ends while
/// its channel is behind is drawn as it ended first, once the credit is
/// back, then `Exited`. The program never waits for any of this. On a
/// connection that subscribed, `Exited` (or `Lost`) waits until the event
/// saying the terminal ended has been sent on channel 0.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn forward(
    terminal: Arc<Terminal>,
    (me, person, version): (u64, terminal::Person, u32),
    channel: u16,
    mut events: broadcast::Receiver<Event>,
    already: Option<Event>,
    history: Option<(terminal::PendingHistory, usize)>,
    credit: Arc<Credit>,
    out: mpsc::Sender<(u16, ServerMsg)>,
    pause: test_hooks::WhenBehind,
    log: Arc<Events>,
) {
    let ending = |how: Event| {
        let (terminal, log) = (terminal.clone(), log.clone());
        async move {
            if let Some(seq) = terminal.ended_at() {
                crate::events::listed_first(&log, me, seq).await;
            }
            end_message(how)
        }
    };
    let mut returned = credit.returned.subscribe();
    let mut behind = false;
    // The program ended while this channel was behind: said after the redraw.
    let mut ended: Option<Event> = None;
    let send = |msg: ServerMsg| out.send((channel, msg));
    // The history asked for goes first, then the redraw's credit is taken
    // (events meanwhile wait, and one that falls behind is caught up
    // after it, as always).
    if let Some((history, redraw)) = history {
        // Written out on a blocking thread if nobody has yet.
        let bytes = history.bytes().await;
        if !send_history(bytes, &credit, &mut returned, channel, &out).await {
            return;
        }
        credit.take_whole(redraw);
    }
    // It had ended when it was attached (its event went before this
    // channel listened): its redraw was its last screen. Who is here (the
    // joiner too, never its driver: it ended) is said once, then `Exited`.
    if let Some(how) = already {
        if send(ServerMsg::Presence(terminal.presence().to(me, person))).await.is_err() {
            return;
        }
        let _ = send(ending(how).await).await;
        return;
    }
    loop {
        let event = tokio::select! {
            event = events.recv(), if ended.is_none() => event,
            changed = returned.changed(), if behind => {
                if changed.is_err() {
                    return;
                }
                if !credit.is_whole() {
                    continue;
                }
                behind = false;
                let Some((fresh, how)) = catch_up(&terminal, (me, person), &credit, channel, &out).await else { return };
                events = fresh;
                if let Some(how) = how.or(ended.take()) {
                    let _ = send(ending(how).await).await;
                    return;
                }
                continue;
            }
        };
        let msg = match event {
            Ok(Event::Output(bytes)) if !behind => {
                // Grants are marked seen *before* the credit is looked at:
                // one landing from now on (even while this decides) wakes
                // the channel, and one before it is in the credit it sees.
                // The other way round, a grant between the two could make
                // the credit whole unseen, and the channel stay behind.
                returned.borrow_and_update();
                if !credit.take(proto::credit_for(bytes.len())) {
                    pause.stop().await;
                    behind = true;
                    continue;
                }
                ServerMsg::Output(bytes)
            }
            Ok(Event::Presence(p)) if !behind => ServerMsg::Presence(p.to(me, person)),
            Ok(Event::Approximate) if !behind => ServerMsg::ScreenApproximate,
            // The redraw that catches it up says all three.
            Ok(Event::Output(_) | Event::Presence(_) | Event::Approximate) => continue,
            Ok(Event::ControlRequested { by, to }) if to == me => ServerMsg::ControlRequested { by },
            Ok(Event::ControlRequested { .. }) => continue,
            Ok(Event::AskEnded { to, outcome, said }) if to == me => {
                ServerMsg::AskEnded { outcome: said_by(outcome, said, person) }
            }
            Ok(Event::AskWithdrawn { to, by, outcome, said }) if to == me => {
                ServerMsg::AskWithdrawn { by, outcome: said_by(outcome, said, person) }
            }
            Ok(Event::AskEnded { .. } | Event::AskWithdrawn { .. }) => continue,
            // Control ended with a private move: only a
            // peer of 27 reads how; to an older one its presence says it.
            Ok(Event::ControlMoved { how: terminal::How::TakenPrivate { .. }, .. })
                if version < proto::PRIVATE_MOVE_SINCE =>
            {
                continue;
            }
            // How control moved, as a value: still told
            // while behind, as asks are; never to an older client.
            Ok(Event::ControlMoved { from, to, how }) if version >= proto::TELLS_SINCE => {
                let told = |w: &Option<terminal::Who>| w.as_ref().map(|w| w.told(person));
                ServerMsg::ControlMoved(proto::ControlMove { from: told(&from), to: told(&to), how: how.told(person) })
            }
            Ok(Event::ControlMoved { .. }) => continue,
            Ok(Event::Unreachable) => ServerMsg::Error { id: None, message: unreachable_why(&terminal.address()) },
            Ok(Event::Notice { to, notice: terminal::Notice::TakenAgain }) if to == me => {
                terminal.taken_again_sent(me);
                taken_again(&terminal, version)
            }
            Ok(Event::Notice { to, notice: terminal::Notice::KeysGoNowhere { driver } })
                if to == me && version >= proto::TELLS_SINCE =>
            {
                ServerMsg::Notice(proto::Notice::KeysGoNowhere { driver: driver.map(|w| w.told(person)) })
            }
            // Keys held while its holder was reached again: refused as
            // they were sent, as any input is told, or dropped.
            Ok(Event::Notice { to, notice: terminal::Notice::HeldRefused(told) }) if to == me => {
                match (&told, version >= proto::TELLS_SINCE) {
                    (terminal::Told::InputStopped { .. }, true) => ServerMsg::Notice(proto::Notice::InputStopped),
                    (terminal::Told::InputRefusedOnce { .. }, true) => {
                        ServerMsg::Notice(proto::Notice::InputRefusedOnce)
                    }
                    _ => ServerMsg::Error { id: None, message: told.to_string() },
                }
            }
            Ok(Event::Notice { to, notice: terminal::Notice::HeldDropped(why) }) if to == me => {
                ServerMsg::Error { id: None, message: why }
            }
            Ok(Event::Notice { .. }) => continue,
            // Said even while behind: it isn't the screen, and the redraw
            // that catches up doesn't say changes.
            Ok(Event::Agent(status)) => ServerMsg::AgentStatus(status),
            // Taken into a private session this connection may not see:
            // nothing more of it is passed on; the daemon
            // closes the channel, saying nothing of why.
            Ok(Event::TakenPrivate { stay }) if !stay.contains(&me) => return,
            Ok(Event::TakenPrivate { .. }) => continue,
            Ok(how @ (Event::Exited { .. } | Event::Lost)) => {
                if behind {
                    ended = Some(how);
                    continue;
                }
                let _ = send(ending(how).await).await;
                return;
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                // Seen before it looks, as above.
                returned.borrow_and_update();
                if !credit.is_whole() {
                    pause.stop().await;
                    behind = true;
                    continue;
                }
                let Some((fresh, how)) = catch_up(&terminal, (me, person), &credit, channel, &out).await else {
                    return;
                };
                events = fresh;
                // Control news was dropped with the rest: a streak of keys
                // that went nowhere is told again from its next key.
                terminal.nowhere_lost(me);
                // Its notices were dropped with the rest: one still owed is said now.
                if terminal.taken_again_owed(me) && send(taken_again(&terminal, version)).await.is_err() {
                    return;
                }
                if let Some(how) = how {
                    let _ = send(ending(how).await).await;
                    return;
                }
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if send(msg).await.is_err() {
            return;
        }
    }
}
