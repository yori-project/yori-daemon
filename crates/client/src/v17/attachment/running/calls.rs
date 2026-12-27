//! The app's calls while the attachment is connected, each carried out
//! on its channel as the daemon there takes it.

use super::{Running, Step};
use crate::v17::attachment::channel::{Channel, close, close_and_wait, send_keys};
use crate::v17::attachment::{Command, Keys, LOOK_SETTLES, OLD_DAEMON};
use crate::{Event, Feature, MachineState};
use tokio::sync::oneshot;
use yori_proto::ClientMsg;

impl Running {
    /// A call of the app's (`None`: the app dropped the attachment).
    pub(super) async fn call(
        &mut self,
        command: Option<Command>,
        channel: &mut Channel,
        keys: &mut Keys,
        ending: bool,
    ) -> Step {
        // Read while it ends too, for a close only: its channel is
        // closed or closing already, so it is answered at once.
        if ending {
            return answer_while_ending(command);
        }
        // The attachment was dropped: closing the channel detaches.
        let Some(command) = command else {
            send_keys(channel, keys.all()).await;
            close(&self.open, channel).await;
            return Step::Done;
        };
        if let Command::Close(done) = command {
            self.close_now(channel, keys, done).await;
            return Step::Done;
        }
        self.carry_out(command, channel, keys).await
    }

    /// `command`, and while the machine isn't answering, the keys queued
    /// right after it, merged; the first other call goes after them,
    /// never merged.
    async fn carry_out(&mut self, command: Command, channel: &mut Channel, keys: &mut Keys) -> Step {
        let blind = matches!(*self.state.borrow_and_update(), MachineState::NotAnswering);
        let mut next = Some(command);
        let mut taken = 0;
        while let Some(command) = next.take() {
            let msg = match command {
                Command::Input(bytes) if blind => {
                    keys.push(&bytes);
                    taken += 1;
                    if taken < crate::Attachment::QUEUE {
                        next = self.commands.try_recv().ok();
                    }
                    continue;
                }
                // Right behind keys typed blind: they go first.
                Command::Close(done) => {
                    self.close_now(channel, keys, done).await;
                    return Step::Done;
                }
                command @ (Command::Input(_) | Command::Resize(_) | Command::Seen(_) | Command::Look(_)) => {
                    self.message_for(command)
                }
                Command::MicStart(reply) => {
                    if !self.core.can(Feature::Mic) {
                        let _ = reply.send(Err(crate::Error::Refused(
                            "this machine's yori does not support microphone pass-through".into(),
                        )));
                        continue;
                    }
                    self.fail_pending_mic(crate::Error::Closed);
                    let id = self.core.id();
                    self.pending_mic_start = Some((id, reply));
                    Some(ClientMsg::MicStart { id, start: yori_proto::mic::MicStart::default() })
                }
                Command::MicStop => {
                    self.fail_pending_mic(crate::Error::Closed);
                    Some(ClientMsg::MicStop { id: self.core.id() })
                }
                Command::MicAudio(audio) => {
                    let _ = channel.link.send_now(channel.number, &ClientMsg::MicAudio(audio));
                    continue;
                }
                command @ (Command::Take
                | Command::AskOnly
                | Command::CancelAsk
                | Command::NotNow(_)
                | Command::HandBack
                | Command::Give(_)) => self.control_message(command),
            };
            let Some(msg) = msg else { continue };
            send_keys(channel, keys.all()).await;
            // All terminal channel calls share the urgent queue so they stay
            // strictly in FIFO order relative to one another while overtaking
            // bulk `Credit`, file upload `Data`, and channel-0 traffic.
            let _ = channel.link.send_urgent(channel.number, &msg).await;
        }
        send_keys(channel, if blind { keys.full() } else { keys.all() }).await;
        Step::Carry
    }

    /// Detach now, the keys waiting sent first, and say so once the daemon
    /// has closed the channel.
    async fn close_now(&self, channel: &mut Channel, keys: &mut Keys, done: oneshot::Sender<()>) {
        send_keys(channel, keys.all()).await;
        close_and_wait(&self.open, channel).await;
        let _ = done.send(());
    }

    /// The message a call that isn't about who drives goes as, if it goes
    /// as one now.
    fn message_for(&mut self, command: Command) -> Option<ClientMsg> {
        match command {
            Command::Input(bytes) => Some(ClientMsg::Input(bytes)),
            Command::Resize(size) => {
                self.size = size;
                Some(ClientMsg::Resize { id: self.core.id(), cols: size.cols, rows: size.rows })
            }
            // A daemon without it keeps no seen: nothing to say.
            Command::Seen(_) if !self.core.can(Feature::Seen) => None,
            Command::Seen(turn) => Some(ClientMsg::Seen { turn }),
            // Said once it has stayed, never at once.
            Command::Look(looking) => {
                self.looking = looking;
                self.settles = (looking != self.told_looking).then(|| tokio::time::Instant::now() + LOOK_SETTLES);
                None
            }
            // [`Running::carry_out`] sends here only the calls above.
            other => unreachable!("not a call this words: {other:?}"),
        }
    }

    /// The message a call about who drives goes as, as this daemon takes
    /// it: `None` for one it can't take, said to the app as an error.
    fn control_message(&mut self, command: Command) -> Option<ClientMsg> {
        match command {
            Command::Take => Some(ClientMsg::TakeControl { id: self.core.id() }),
            Command::AskOnly => Some(self.ask_only()),
            Command::CancelAsk | Command::NotNow(_) if !self.core.can(Feature::Asks) => {
                self.pending.push(Event::Error(OLD_DAEMON.into()));
                None
            }
            Command::CancelAsk => Some(ClientMsg::CancelAsk { id: self.core.id() }),
            Command::NotNow(by) => Some(ClientMsg::TurnDown { id: self.core.id(), by: by.0 }),
            Command::HandBack => Some(self.hand_back()),
            Command::Give(to) => Some(ClientMsg::GiveControl { id: self.core.id(), to: to.0 }),
            // [`Running::carry_out`] sends here only the calls above.
            other => unreachable!("not a call about who drives: {other:?}"),
        }
    }

    /// An ask, never a take.
    fn ask_only(&self) -> ClientMsg {
        // A daemon before asks takes `TakeControl` as an
        // ask from an Editor, and as a take from an Owner.
        if !self.core.can(Feature::Asks) {
            return ClientMsg::TakeControl { id: self.core.id() };
        }
        ClientMsg::AskControl { id: self.core.id() }
    }

    /// Handing control back: decided by the daemon; before it could, the
    /// most an older one does: stop driving.
    fn hand_back(&self) -> ClientMsg {
        if self.core.can(Feature::ControlNews) {
            return ClientMsg::HandBack { id: self.core.id() };
        }
        ClientMsg::ReleaseControl { id: self.core.id() }
    }
}

/// A call while the attachment ends: only a close is answered, at once.
fn answer_while_ending(command: Option<Command>) -> Step {
    match command {
        Some(Command::Close(done)) => {
            let _ = done.send(());
            Step::Done
        }
        Some(Command::MicStart(reply)) => {
            let _ = reply.send(Err(crate::Error::Closed));
            Step::Carry
        }
        None => Step::Done,
        // Nothing else reaches a terminal that has ended.
        Some(_) => Step::Carry,
    }
}
