//! A terminal's events passed on to one channel within its credit: output,
//! a redraw when it fell behind, and what control, asks and presence say.

use crate::catch_up::{Member, catch_up, end_message, said_by, send_history};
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
    member: Member,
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
                crate::events::listed_first(&log, member.id, seq).await;
            }
            end_message(how)
        }
    };
    let mut returned = credit.returned.subscribe();
    let mut behind = false;
    // The program ended while this channel was behind: said after the redraw.
    let mut ended: Option<Event> = None;
    let send = |msg: ServerMsg| out.send((channel, msg));
    if let Some((history, redraw)) = history {
        let bytes = history.bytes().await;
        if !send_history(bytes, &credit, &mut returned, channel, &out).await {
            return;
        }
        credit.take_whole(redraw);
    }
    if !send_initial_extras(member, channel, &out).await {
        return;
    }
    if let Some(how) = already {
        if send(ServerMsg::Presence(terminal.presence().to(member.id, member.person))).await.is_err() {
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
                let Some((fresh, how)) = catch_up(&terminal, member, &credit, channel, &out).await else { return };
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
                returned.borrow_and_update();
                if !credit.take(proto::credit_for(bytes.len())) {
                    pause.stop().await;
                    behind = true;
                    continue;
                }
                ServerMsg::Output(bytes)
            }
            Ok(how @ (Event::Exited { .. } | Event::Lost)) => {
                if behind {
                    ended = Some(how);
                    continue;
                }
                let _ = send(ending(how).await).await;
                return;
            }
            Ok(ev) => match forward_event(&terminal, member, behind, ev) {
                Step::Send(msg) => *msg,
                Step::Skip => continue,
                Step::Stop => return,
            },
            Err(broadcast::error::RecvError::Lagged(_)) => {
                returned.borrow_and_update();
                if !credit.is_whole() {
                    pause.stop().await;
                    behind = true;
                    continue;
                }
                let Some((fresh, how)) = catch_up(&terminal, member, &credit, channel, &out).await else { return };
                events = fresh;
                terminal.nowhere_lost(member.id);
                if terminal.taken_again_owed(member.id)
                    && send(ServerMsg::Notice(proto::Notice::InputTakenAgain)).await.is_err()
                {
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

enum Step {
    Send(Box<ServerMsg>),
    Skip,
    Stop,
}

fn forward_event(terminal: &Terminal, member: Member, behind: bool, event: Event) -> Step {
    let (me, person) = (member.id, member.person);
    let msg = match event {
        Event::Presence(p) if !behind => ServerMsg::Presence(p.to(me, person)),
        Event::Approximate if !behind => ServerMsg::ScreenApproximate,
        Event::Output(_) | Event::Presence(_) | Event::Approximate => return Step::Skip,
        Event::ControlRequested { by, to } if to == me => ServerMsg::ControlRequested { by },
        Event::AskEnded { to, outcome, said } if to == me => {
            ServerMsg::AskEnded { outcome: said_by(outcome, said, person) }
        }
        Event::AskWithdrawn { to, by, outcome, said } if to == me => {
            ServerMsg::AskWithdrawn { by, outcome: said_by(outcome, said, person) }
        }
        Event::ControlRequested { .. } | Event::AskEnded { .. } | Event::AskWithdrawn { .. } => return Step::Skip,
        Event::ControlMoved { from, to, how } => {
            let told = |w: &Option<terminal::Who>| w.as_ref().map(|w| w.told(person));
            ServerMsg::ControlMoved(proto::ControlMove { from: told(&from), to: told(&to), how: how.told(person) })
        }
        Event::Unreachable => ServerMsg::Error { id: None, message: unreachable_why(&terminal.address()) },
        Event::Notice { to, notice } if to == me => {
            return Step::Send(Box::new(notice_msg(terminal, me, person, notice)));
        }
        Event::Notice { .. } => return Step::Skip,
        Event::Agent(status) => ServerMsg::AgentStatus(status),
        Event::InputMode(mode) if member.input_mode => ServerMsg::InputMode(mode),
        Event::InputMode(_) => return Step::Skip,
        Event::TakenPrivate { stay } if !stay.contains(&me) => return Step::Stop,
        Event::TakenPrivate { .. } => return Step::Skip,
        ev @ (Event::MicStopped { .. } | Event::MicRecording { .. }) => return forward_mic_event(member, ev),
        Event::Exited { .. } | Event::Lost => unreachable!("handled in forward loop"),
    };
    Step::Send(Box::new(msg))
}

async fn send_initial_extras(member: Member, channel: u16, out: &mpsc::Sender<(u16, ServerMsg)>) -> bool {
    if let Some(mode) = member.initial_mode
        && out.send((channel, ServerMsg::InputMode(mode))).await.is_err()
    {
        return false;
    }
    if member.initial_mic_recording && out.send((channel, ServerMsg::MicRecording { recording: true })).await.is_err() {
        return false;
    }
    true
}

fn forward_mic_event(member: Member, event: Event) -> Step {
    if !member.mic {
        return Step::Skip;
    }
    match event {
        Event::MicStopped { to, reason } if to == member.id => Step::Send(Box::new(ServerMsg::MicStopped { reason })),
        Event::MicRecording { recording } => Step::Send(Box::new(ServerMsg::MicRecording { recording })),
        _ => Step::Skip,
    }
}

fn notice_msg(terminal: &Terminal, me: u64, person: terminal::Person, notice: terminal::Notice) -> ServerMsg {
    match notice {
        terminal::Notice::TakenAgain => {
            terminal.taken_again_sent(me);
            ServerMsg::Notice(proto::Notice::InputTakenAgain)
        }
        terminal::Notice::KeysGoNowhere { driver } => {
            ServerMsg::Notice(proto::Notice::KeysGoNowhere { driver: driver.map(|w| w.told(person)) })
        }
        terminal::Notice::HeldRefused(told) => match &told {
            terminal::Told::InputStopped { .. } => ServerMsg::Notice(proto::Notice::InputStopped),
            terminal::Told::InputRefusedOnce { .. } => ServerMsg::Notice(proto::Notice::InputRefusedOnce),
            _ => ServerMsg::Error { id: None, message: told.to_string() },
        },
        terminal::Notice::HeldDropped(why) => ServerMsg::Error { id: None, message: why },
    }
}
