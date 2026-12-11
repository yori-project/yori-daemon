//! Each message from the daemon applied to a client's view: screens fed,
//! replies kept, transfers and invites followed, and the messages it answers
//! with.

use super::replies::{InviteView, JoinAsked, Reply, Transfer, TransferEnd};
use super::term_view::{Stretch, TermView};
use super::view::View;
use std::time::Duration;
use yori_proto::{self as proto, ClientMsg, ServerMsg, Stream};

/// How many replies a view keeps. Requests are sent one at a time and
/// their waiters look at every change, so only the latest few matter.
const KEPT_REPLIES: usize = 32;

impl View {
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

    /// A message on `channel`. Returns what to send back: credit for the
    /// bytes it fed to a screen, and `Close` for a channel whose terminal
    /// ended (so its number is free again).
    pub(super) fn apply(&mut self, channel: u16, msg: ServerMsg, at: Duration) -> Vec<ClientMsg> {
        if let Some(waiting) = self.unread.get_mut(&channel) {
            waiting.push(msg);
            return Vec::new();
        }
        let mut back = Vec::new();
        let credited = msg.credited();
        if credited > 0 {
            back.push(ClientMsg::Credit { bytes: u32::try_from(credited).unwrap_or(u32::MAX) });
        }
        if matches!(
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
        ) {
            self.events += 1;
        }
        // A transfer's channel ends with its last message: closed then, so
        // its number is free again.
        if msg.ends_transfer() {
            back.push(ClientMsg::Close);
        }
        if channel == 0
            && matches!(
                msg,
                ServerMsg::Snapshot { .. } | ServerMsg::Resumed { .. } | ServerMsg::Event { .. } | ServerMsg::Missed
            )
        {
            let sees_all = self.sees_all;
            self.subscription.get_or_insert_default().apply(&msg, sees_all);
        }
        let address = self.channels.get(&channel).cloned();
        match msg {
            ServerMsg::Attached { id, terminal, cols, rows, screen, .. } => {
                let fresh = match TermView::new(cols, rows) {
                    Ok(t) => t,
                    Err(e) => {
                        self.closed = Some(format!("the daemon attached a {cols}x{rows} screen: {e:#}"));
                        return back;
                    }
                };
                let t = match self.terminals.iter().position(|(n, _)| *n == terminal) {
                    // Attached again: a fresh screen, but keep what was seen before.
                    Some(i) => {
                        let t = &mut self.terminals[i].1;
                        t.screen = fresh.screen;
                        t.presence = None;
                        t.ended = None;
                        t.approximate = false;
                        t.lost = false;
                        t
                    }
                    None => {
                        self.terminals.push((terminal.clone(), fresh));
                        let last = self.terminals.len() - 1;
                        &mut self.terminals[last].1
                    }
                };
                if self.with_history.remove(&id) {
                    // The history comes first, then this redraw.
                    t.held = Some(screen);
                } else {
                    t.screen.feed(&screen);
                    t.log.extend_from_slice(&screen);
                    t.stretches.push(Stretch { size: (cols, rows), redraw: screen.to_vec(), live: Vec::new() });
                }
                self.channels.insert(channel, terminal.clone());
                self.reply(Some(id), Reply::Attached(terminal));
            }
            ServerMsg::Output(bytes) => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.screen.feed(&bytes);
                    t.log.extend_from_slice(&bytes);
                    if let Some(stretch) = t.stretches.last_mut() {
                        stretch.live.extend_from_slice(&bytes);
                    }
                    if let Some(title) = t.screen.title()
                        && t.titles.last().map(|(_, s)| s) != Some(&title)
                    {
                        t.titles.push((at, title));
                    }
                }
            }
            ServerMsg::History { bytes, last } => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.screen.feed(&bytes);
                    t.log.extend_from_slice(&bytes);
                    if last && let Some(screen) = t.held.take() {
                        t.screen.end_history();
                        t.screen.feed(&screen);
                        t.log.extend_from_slice(&screen);
                        let size = t.screen.size();
                        t.stretches.push(Stretch { size, redraw: screen.to_vec(), live: Vec::new() });
                    }
                }
            }
            ServerMsg::Screen(bytes) => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.redrawn(&bytes);
                    t.redraws += 1;
                }
            }
            ServerMsg::Presence(p) => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    if t.screen.size() != (p.cols, p.rows) {
                        let _ = t.screen.resize(p.cols, p.rows);
                    }
                    t.presence_history.push((at, p.clone()));
                    t.presence = Some(p);
                }
            }
            ServerMsg::ControlRequested { by } => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.asked_by.push(by);
                }
            }
            // How an ask ended, each side's.
            ServerMsg::AskEnded { outcome } => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.ask_ended.push(outcome);
                }
            }
            ServerMsg::AskWithdrawn { by, outcome } => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.withdrawn.push((by, outcome));
                }
            }
            // What the daemon tells as values: how control
            // moved isn't checked by these people; a notice or a refusal
            // reads as the daemon's words before, so a story reads either.
            ServerMsg::ControlMoved(_)
            | ServerMsg::Notice(proto::Notice::KeysGoNowhere { .. })
            | ServerMsg::AccessChanged
            | ServerMsg::HistoryAdded { .. } => {}
            ServerMsg::Notice(n) => {
                let at = address.clone().unwrap_or_default();
                let message = match n {
                    proto::Notice::InputStopped => proto::input_stopped(&at),
                    proto::Notice::InputTakenAgain => proto::input_taken_again(&at),
                    _ => proto::input_refused_once(&at),
                };
                self.reply(None, Reply::Error(message));
            }
            ServerMsg::Refused { id, refusal: proto::Refusal::NotNow { by, seconds } } => {
                self.reply(Some(id), Reply::Error(format!("{} said not now: ask again in {seconds} s", by.name)))
            }
            // Orchestration's answers and refusals, whole.
            answer @ (ServerMsg::Refused { .. }
            | ServerMsg::Ran { .. }
            | ServerMsg::Text { .. }
            | ServerMsg::Caller { .. }
            | ServerMsg::MovedPrivate { .. }
            | ServerMsg::WorktreeList { .. }
            | ServerMsg::WorktreeRemoved { .. }
            | ServerMsg::PortList { .. }) => self.reply(answer.id(), Reply::Answer(Box::new(answer))),
            ServerMsg::Exited { code } => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.ended = Some(code);
                }
                back.push(ClientMsg::Close);
            }
            ServerMsg::Lost => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.lost = true;
                    t.ended = Some(None);
                }
                back.push(ClientMsg::Close);
            }
            ServerMsg::ScreenApproximate => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.approximate = true;
                }
            }
            ServerMsg::AgentStatus(status) => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.agent.push(status);
                }
            }
            // Its `Closed` follows.
            ServerMsg::TakenPrivate { by } => {
                if let Some(t) = address.as_deref().and_then(|a| self.terminal_mut(a)) {
                    t.taken_private = Some(by);
                }
            }
            ServerMsg::Closed => {
                if let Some(address) = self.channels.remove(&channel) {
                    self.reply(None, Reply::Closed(address));
                }
                if let Some(t) = self.transfer_on(channel) {
                    t.channel = None;
                }
            }
            ServerMsg::ExecStarted { id } | ServerMsg::Ready { id } => {
                let credit = i64::from(proto::CHANNEL_CREDIT);
                self.transfers.insert(id, Transfer { channel: Some(channel), credit, ..Transfer::default() });
                self.reply(Some(id), Reply::Opened);
            }
            ServerMsg::Reading { id, file } => {
                self.transfers.insert(id, Transfer { channel: Some(channel), file: Some(file), ..Transfer::default() });
                self.reply(Some(id), Reply::Opened);
            }
            ServerMsg::ExecOutput { stream, bytes } => {
                if let Some(t) = self.transfer_on(channel) {
                    match stream {
                        Stream::Stdout => t.stdout.extend_from_slice(&bytes),
                        Stream::Stderr => t.stderr.extend_from_slice(&bytes),
                    }
                }
            }
            ServerMsg::Data(bytes) => {
                if let Some(t) = self.transfer_on(channel) {
                    t.stdout.extend_from_slice(&bytes);
                }
            }
            ServerMsg::Credit { bytes } => {
                if let Some(t) = self.transfer_on(channel) {
                    t.credit += i64::from(bytes);
                }
            }
            ServerMsg::ExecEnded(end) => self.ended_transfer(channel, TransferEnd::Exec(end)),
            ServerMsg::ReadEnded { cut } => self.ended_transfer(channel, TransferEnd::Read { cut }),
            ServerMsg::Written { file } => self.ended_transfer(channel, TransferEnd::Written(file)),
            ServerMsg::Failed { message } => {
                // A refusal too, for `is_refused`.
                self.reply(None, Reply::Error(message.clone()));
                self.ended_transfer(channel, TransferEnd::Failed(message));
            }
            ServerMsg::Edited { id, file } => self.reply(Some(id), Reply::Edited(file)),
            ServerMsg::Listing { id, entries, .. } => self.reply(Some(id), Reply::Listing(entries)),
            ServerMsg::Created { id, terminal } => self.reply(Some(id), Reply::Created(terminal)),
            ServerMsg::Joined { id, .. } => self.reply(Some(id), Reply::Joined),
            ServerMsg::Snapshot { id: Some(id), sessions, .. } => self.reply(Some(id), Reply::Snapshot(sessions)),
            ServerMsg::Resumed { id, .. } => self.reply(Some(id), Reply::Resumed),
            // Kept in the subscription (above).
            ServerMsg::Snapshot { id: None, .. } | ServerMsg::Event { .. } | ServerMsg::Missed => {}
            ServerMsg::Done { id } => self.reply(Some(id), Reply::Done),
            ServerMsg::Error { id, message } => self.reply(id, Reply::Error(message)),
            // Scenarios read limits through `yori holders`.
            ServerMsg::Status { id, status, .. } => self.reply(Some(id), Reply::Status(Box::new(status))),
            ServerMsg::HandoverOk { id, .. } | ServerMsg::HandingOverInPlace { id, .. } => {
                self.reply(Some(id), Reply::HandoverOk)
            }
            answer @ (ServerMsg::Key { .. }
            | ServerMsg::Net { .. }
            | ServerMsg::Trust { .. }
            | ServerMsg::Untrusted { .. }
            | ServerMsg::Trusted { .. }
            | ServerMsg::Machines { .. }
            | ServerMsg::MachineAdded { .. }
            | ServerMsg::Nearby { .. }
            | ServerMsg::WatchingNearby { .. }
            | ServerMsg::Pairing { .. }
            | ServerMsg::Invites { .. }
            | ServerMsg::LastUpdate { .. }
            | ServerMsg::SessionHistory { .. }
            | ServerMsg::SessionsEnded { .. }) => self.reply(answer.id(), Reply::Answer(Box::new(answer))),
            ServerMsg::Inviting { id, invite, code } => {
                let _ = invite;
                self.invites.insert(channel, InviteView { code, ..InviteView::default() });
                self.reply(Some(id), Reply::Inviting(channel));
            }
            ServerMsg::JoinAsked { join, name, fingerprint, code, .. } => {
                if let Some(i) = self.invites.get_mut(&channel) {
                    i.asked.push(JoinAsked { join, name, fingerprint, code });
                }
            }
            ServerMsg::JoinEnded { join, outcome } => {
                if let Some(i) = self.invites.get_mut(&channel) {
                    i.ended.push((join, outcome));
                }
            }
            ServerMsg::InviteEnded { why } => {
                if let Some(i) = self.invites.get_mut(&channel) {
                    i.over = Some(why);
                }
                back.push(ClientMsg::Close);
            }
            // As a value from protocol 20, in the words an
            // older daemon said it in, so a story reads either the same.
            ServerMsg::InviteOver { how } => {
                if let Some(i) = self.invites.get_mut(&channel) {
                    i.over = Some(match how {
                        yori_proto::InviteEnd::Used { by } => format!("it was used: {by} joined"),
                        yori_proto::InviteEnd::Expired => "it expired".into(),
                        yori_proto::InviteEnd::Revoked => "it was taken away".into(),
                        yori_proto::InviteEnd::Failed => "3 joins with it failed, so it was revoked".into(),
                        yori_proto::InviteEnd::SessionEnded => "its session ended".into(),
                    });
                }
                back.push(ClientMsg::Close);
            }
            ServerMsg::NearbyFound(found) => {
                self.nearby.retain(|m| m.fingerprint != found.fingerprint);
                self.nearby.push(found);
            }
            ServerMsg::NearbyGone { fingerprint } => self.nearby.retain(|m| m.fingerprint != fingerprint),
            ServerMsg::NearbyEnded { .. } => {
                self.nearby.clear();
                back.push(ClientMsg::Close);
            }
            ServerMsg::Release { latest } => self.release = Some(latest),
            // People pair at the command line (S-031, S-032), never through
            // this client: a pairing's channel says nothing it shows.
            ServerMsg::PairCode(_)
            | ServerMsg::PairConfirmed
            | ServerMsg::PairEnded(_)
            | ServerMsg::PairClosed { .. }
            | ServerMsg::PairNotice { .. }
            | ServerMsg::HomeRelay { .. } => {}
            // People chat through the client crate, never
            // through this client, which asks nothing of a chat.
            ServerMsg::ChatWatching { .. }
            | ServerMsg::ChatItem(_)
            | ServerMsg::ChatNews(_)
            | ServerMsg::ChatEnded(_)
            | ServerMsg::ChatAgain(_)
            | ServerMsg::ChatPosted { .. }
            | ServerMsg::ChatKeyPackage { .. }
            | ServerMsg::ChatRefused { .. }
            | ServerMsg::LetInNoMore { .. } => {}
            // Shown by the app alone; the files not read are told only to
            // a client whose hello lists them, which this one's doesn't
            // (`speech::reads`).
            ServerMsg::DirectPaths { .. } | ServerMsg::FilesNotRead(_) => {}
            // People forward at the command line (`yori forward`), never
            // through this client, whose hello lists no forwards either.
            ServerMsg::Forwarding(_) => {}
        }
        back
    }
}
