//! Attaching again by itself once the connection ends.

use super::{Running, hand_one};
use crate::v17::Core;
use crate::v17::attachment::Command;
use crate::v17::attachment::channel::{Channel, close_and_wait, grant};
use crate::v17::link::{Link, Opening};
use crate::v17::sessions::find;
use crate::{Error, Event, MachineState};
use std::sync::Arc;
use tokio::sync::{oneshot, watch};
use yori_proto::ClientMsg;

impl Running {
    /// The connection ended: wait for the next and attach again. `None`
    /// when there's nothing to attach to any more, or the app has gone.
    /// A machine that no longer trusts this home is never dialed again, so
    /// nothing would come: `Detached`, saying so.
    pub(super) async fn reconnect(&mut self, old: &Arc<Link>) -> Option<Channel> {
        self.pending.push(Event::Reconnecting);
        let core = self.core.clone();
        let mut gone: Option<Arc<Link>> = Some(old.clone());
        let mut state = core.state();
        loop {
            let link = self.next_link(&core, &mut state, gone.as_ref()).await?;
            // Never with history: the screen it had keeps its own.
            match core.attach(&link, &self.terminal, self.size, false).await {
                Ok(opening) => return self.attached_again(&link, opening).await,
                // That connection ended too: the next.
                Err(Error::Disconnected) => gone = Some(link),
                Err(e) => {
                    // Exited terminals stay listed and can be attached: one
                    // that can't is gone (removed, or lost meanwhile).
                    let listed = find(&core.subscribe().borrow(), &self.terminal).is_some();
                    self.pending.push(if listed { Event::Error(e.to_string()) } else { Event::Lost });
                    return None;
                }
            }
        }
    }

    /// The next connection after `gone`, the app's calls taken and its
    /// events handed on meanwhile; `None` when there's nothing to attach
    /// to any more, or the app has gone.
    async fn next_link(
        &mut self,
        core: &Arc<Core>,
        state: &mut watch::Receiver<MachineState>,
        gone: Option<&Arc<Link>>,
    ) -> Option<Arc<Link>> {
        loop {
            let fed = self.fed.clone();
            tokio::select! {
                _ = state.wait_for(|s| matches!(s, MachineState::NotTrusted { .. })) => {
                    self.pending.push(Event::Detached(core.removed()));
                    return None;
                }
                command = self.commands.recv() => {
                    match command {
                        None => return None,
                        Some(Command::Resize(size)) => self.size = size,
                        Some(Command::Look(looking)) => self.looking = looking,
                        // Nothing to close: detached at once.
                        Some(Command::Close(done)) => {
                            let _ = done.send(());
                            return None;
                        }
                        // Keys and control can't reach anything meanwhile.
                        Some(_) => {}
                    }
                }
                permit = self.events.reserve(), if !self.pending.is_empty() => {
                    let Ok(permit) = permit else { return None };
                    hand_one(permit, &mut self.pending);
                }
                _ = fed.more.notified() => {
                    // Fed from the channel that went: nothing to grant.
                    self.owed.fed(self.fed.take());
                }
                link = core.next_link(gone) => return link,
            }
        }
    }

    /// Attached again on `link`: the new channel, told what was asked
    /// while attaching; `None` if the app closed it meanwhile.
    async fn attached_again(&mut self, link: &Arc<Link>, opening: Opening) -> Option<Channel> {
        // Asked while attaching again: keys go nowhere (they were
        // typed at a screen that wasn't there), the latest size counts.
        let asked = self.size;
        let closing = self.asked_while_attaching();
        let (mut channel, now) = self.opened(link, opening);
        if let Some(done) = closing {
            close_and_wait(&self.open, &mut channel).await;
            let _ = done.send(());
            return None;
        }
        grant(&channel, now).await;
        // The new channel is told where its person looks at
        // once: they didn't move, the connection did.
        self.settles = None;
        self.told_looking = self.looking;
        if self.looking {
            let _ = link.send(channel.number, &ClientMsg::Looking { looking: true }).await;
        }
        if self.size != asked {
            let resize = ClientMsg::Resize { id: self.core.id(), cols: self.size.cols, rows: self.size.rows };
            let _ = link.send(channel.number, &resize).await;
        }
        Some(channel)
    }

    /// The calls the app made while attaching again: the latest size and
    /// where its person looks are kept, and a close, if one was asked.
    fn asked_while_attaching(&mut self) -> Option<oneshot::Sender<()>> {
        let mut closing = None;
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::Resize(size) => self.size = size,
                Command::Look(looking) => self.looking = looking,
                Command::Close(done) => closing = Some(done),
                _ => {}
            }
        }
        closing
    }
}
