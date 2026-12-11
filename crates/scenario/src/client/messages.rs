//! Each message from the daemon applied to a client's view: screens fed,
//! replies kept, transfers and invites followed, and the messages it answers
//! with. Each family of messages has its own handler ([`families`]).

mod answers;
mod families;
mod invites;
mod nearby;
mod terminal;
mod transfers;

use super::replies::{Reply, Transfer, TransferEnd};
use super::term_view::TermView;
use super::view::View;
use families::{Told, told};
use std::time::Duration;
use yori_proto::{ClientMsg, ServerMsg};

/// How many replies a view keeps. Requests are sent one at a time and
/// their waiters look at every change, so only the latest few matter.
const KEPT_REPLIES: usize = 32;

impl View {
    /// A message on `channel`. Returns what to send back: credit for the
    /// bytes it fed to a screen, and `Close` for a channel whose terminal
    /// ended (so its number is free again).
    pub(super) fn apply(&mut self, channel: u16, msg: ServerMsg, at: Duration) -> Vec<ClientMsg> {
        if let Some(waiting) = self.unread.get_mut(&channel) {
            waiting.push(msg);
            return Vec::new();
        }
        let back = answered_with(&msg);
        if counts_as_an_event(&msg) {
            self.events += 1;
        }
        if channel == 0 && is_of_the_subscription(&msg) {
            let sees_all = self.sees_all;
            self.subscription.get_or_insert_default().apply(&msg, sees_all);
        }
        self.apply_told(channel, msg, at);
        back
    }

    fn apply_told(&mut self, channel: u16, msg: ServerMsg, at: Duration) {
        let address = self.channels.get(&channel).cloned();
        match told(&msg) {
            Told::Screen => self.screen_told(channel, address.as_deref(), msg, at),
            Told::TerminalState => self.terminal_state_told(address.as_deref(), msg),
            Told::Answer => self.answer_told(address.as_deref(), msg),
            Told::Replied => self.replied(msg),
            Told::Transfer => self.transfer_told(channel, msg),
            Told::Closed => self.channel_closed(channel),
            Told::Invite => self.invite_told(channel, msg),
            Told::Nearby => self.nearby_told(msg),
            Told::Unshown => {}
        }
    }

    fn terminal_mut(&mut self, name: &str) -> Option<&mut TermView> {
        self.terminals.iter_mut().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    /// The transfer open on `channel`, if one is.
    fn transfer_on(&mut self, channel: u16) -> Option<&mut Transfer> {
        self.transfers.values_mut().find(|t| t.channel == Some(channel))
    }

    fn ended_transfer(&mut self, channel: u16, end: TransferEnd) {
        if let Some(t) = self.transfer_on(channel) {
            t.end = Some(end);
        }
    }

    fn reply(&mut self, id: Option<u64>, r: Reply) {
        if self.replies.len() == KEPT_REPLIES {
            self.replies.pop_front();
        }
        self.replies.push_back((self.replied, id, r));
        self.replied += 1;
    }

    /// The channel closed: its terminal, if one was on it, and its
    /// transfer, if one was, are on no channel now.
    fn channel_closed(&mut self, channel: u16) {
        if let Some(address) = self.channels.remove(&channel) {
            self.reply(None, Reply::Closed(address));
        }
        if let Some(t) = self.transfer_on(channel) {
            t.channel = None;
        }
    }
}

/// What this client sends back for `msg`: credit for the bytes it carried,
/// and `Close` once its channel is over (a transfer's last message, a
/// terminal's end, an invite's or a watch of the machines nearby's), so its
/// number is free again.
fn answered_with(msg: &ServerMsg) -> Vec<ClientMsg> {
    let mut back = Vec::new();
    let credited = msg.credited();
    if credited > 0 {
        back.push(ClientMsg::Credit { bytes: u32::try_from(credited).unwrap_or(u32::MAX) });
    }
    if msg.ends_transfer() || ends_its_channel(msg) {
        back.push(ClientMsg::Close);
    }
    back
}

fn ends_its_channel(msg: &ServerMsg) -> bool {
    matches!(
        msg,
        ServerMsg::Exited { .. }
            | ServerMsg::Lost
            | ServerMsg::InviteEnded { .. }
            | ServerMsg::InviteOver { .. }
            | ServerMsg::NearbyEnded { .. }
    )
}

/// Whether `msg` counts in [`View::events`].
fn counts_as_an_event(msg: &ServerMsg) -> bool {
    matches!(
        msg,
        ServerMsg::Output(_)
            | ServerMsg::Screen(_)
            | ServerMsg::Presence(_)
            | ServerMsg::ControlRequested { .. }
            | ServerMsg::Exited { .. }
            | ServerMsg::Lost
            | ServerMsg::ExecOutput { .. }
            | ServerMsg::Data(_)
            | ServerMsg::Credit { .. }
    )
}

/// Whether `msg`, on channel 0, is kept in the subscription.
fn is_of_the_subscription(msg: &ServerMsg) -> bool {
    matches!(msg, ServerMsg::Snapshot { .. } | ServerMsg::Resumed { .. } | ServerMsg::Event { .. } | ServerMsg::Missed)
}
