//! What a caller asks of a session's chat, through a handle it may keep
//! and clone while the chat's events are being read (a window that reads
//! [`super::SessionChat::next`] and sends at once): sending, adding,
//! accepting, removing, dropping, saying what was read. One
//! implementation, which [`super::SessionChat`]'s own methods call.

#[cfg(feature = "test-hooks")]
use super::Dying;
use super::outcomes::{NotAccepted, NotAdded, NotRemoved, NotSent, Passing, Said};
use super::runner::Command;
use crate::chat::DeviceKey;
use crate::{Error, Runtime};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use yori_chat::Text;

/// The requests of a session's chat ([`super::SessionChat::requests`]):
/// `Clone`, `Send` and `Sync`. Once the chat is dropped every request
/// answers `Err(Error::Closed)`.
#[derive(Clone)]
pub struct ChatRequests {
    commands: mpsc::Sender<Command>,
    /// Ends once the chat is dropped: its sender is the chat's.
    open: watch::Receiver<()>,
    _runtime: Arc<Runtime>,
}

impl ChatRequests {
    pub(super) fn new(
        commands: mpsc::Sender<Command>,
        open: watch::Receiver<()>,
        runtime: Arc<Runtime>,
    ) -> ChatRequests {
        ChatRequests { commands, open, _runtime: runtime }
    }

    /// The command `command` makes with its reply, asked of the runner:
    /// its answer, or `Closed` once the chat is dropped, at once, however
    /// busy the runner is with what came before (a dial, a step under the
    /// folder's lock).
    async fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> Result<T, Error> {
        let mut open = self.open.clone();
        if open.has_changed().is_err() {
            return Err(Error::Closed);
        }
        let (reply, answer) = oneshot::channel();
        let asked = async {
            self.commands.send(command(reply)).await.map_err(|_| Error::Closed)?;
            answer.await.map_err(|_| Error::Closed)
        };
        tokio::select! {
            biased;
            answered = asked => answered,
            // Never told anything: it ends as the chat is dropped.
            _ = open.changed() => Err(Error::Closed),
        }
    }

    /// Send `text` to everyone in the chat: sealed here, for the
    /// devices in the chat alone. Answered once the machine has ordered
    /// it, or why it wasn't sent. It is kept, and told as kept, too.
    pub async fn send(&self, text: impl Into<String>) -> Result<Result<Said, NotSent>, Error> {
        let Ok(text) = Text::new(text) else { return Ok(Err(NotSent::TooLong)) };
        self.ask(|reply| Command::Send { text, reply }).await?
    }

    /// Add `device`, a device that waits to be let in, at a person's word
    /// (one this home's client didn't let in itself). Its add is
    /// posted, for exactly that device key, with a key package the
    /// machine gives for it; it is in the chat once the commit comes back,
    /// and is then passed the chat this home keeps.
    pub async fn add(&self, device: DeviceKey) -> Result<Result<(), NotAdded>, Error> {
        self.ask(|reply| Command::Add { device, reply }).await?
    }

    /// Accept the welcome offered from `device` ([`Standing::Offered`]), at a
    /// person's word, never implied: a device not the session's machine's own
    /// is known for that chat from then on; accepting the machine's own lets in
    /// that welcome alone, and its next is offered again. The welcome is taken
    /// again, joined now.
    pub async fn accept(&self, device: DeviceKey) -> Result<Result<(), NotAccepted>, Error> {
        self.ask(|reply| Command::Accept { device, reply }).await?
    }

    /// Remove `device` from the chat, at a person's word at a device of an
    /// owner of the session's machine: its commit is posted,
    /// and it is out once the commit comes back. It keeps its role and
    /// waits to be let in again; no home lets it in by its record from
    /// then on. The machine refuses it from any other device
    /// (`NotYoursToRemove`).
    pub async fn remove(&self, device: DeviceKey) -> Result<Result<(), NotRemoved>, Error> {
        self.ask(|reply| Command::Remove { device, reply }).await?
    }

    /// Drop the session's chat that is stuck on its machine, at a person's
    /// word at a device of an owner of that machine: one
    /// whose status waits for files that can't be read or relay keys that
    /// can't be loaded ([`Standing::MachineWaits`], [`WhyWaits::is_stuck`]).
    /// The machine reads it again first, and refuses one that isn't stuck
    /// (`NotStuck`), or `OwnersOnly`; the next owner's device to open chat
    /// starts a new one. Asked once: whatever refused it, a person asks
    /// again.
    ///
    /// [`WhyWaits::is_stuck`]: crate::chat::WhyWaits::is_stuck
    pub async fn drop_stuck(&self) -> Result<Result<(), crate::chat::Refusal>, Error> {
        self.ask(|reply| Command::Drop { reply }).await?
    }

    /// This home's person read the chat through the entry the session's
    /// machine ordered `through`: the
    /// machine raises their read mark (never lowering it) and tells each
    /// of their clients what they haven't read now
    /// ([`ChatStatus::unread`]). Asked once; a refusal changes nothing,
    /// and with no chat open nothing is asked.
    pub async fn read(&self, through: u64) -> Result<(), Error> {
        self.ask(|reply| Command::Read { through, reply }).await?
    }

    /// Tests only: as if this client's process died while it sent
    /// `text`, at the moment `dying` says (the home's chat folder as such
    /// a death leaves it): nothing more is done or told.
    #[cfg(feature = "test-hooks")]
    pub async fn die_while_sending_for_tests(&self, text: &str, dying: Dying) -> Result<(), Error> {
        let text = Text::new(text).map_err(|_| Error::NotAnswered("too long".into()))?;
        self.ask(|reply| Command::Die { text, dying, reply }).await
    }

    /// How passing the chat this home keeps on to `device`, which it
    /// added, went: answered once this client is through with what it was
    /// doing (an item taken and all it called for), so a caller about to
    /// drop the chat learns whether it, or another client of this home,
    /// passed it, or whether that is still to do.
    pub async fn passing(&self, device: DeviceKey) -> Result<Passing, Error> {
        self.ask(|reply| Command::Passing { device, reply }).await
    }
}

#[cfg(test)]
mod tests {
    use super::ChatRequests;
    use crate::{Error, Runtime};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::{mpsc, watch};

    #[tokio::test]
    async fn a_request_of_a_dropped_chat_is_answered_closed_at_once_however_busy_its_runner_is() {
        // A runner busy with what came before: it takes nothing more.
        let (commands, _busy) = mpsc::channel(1);
        let (open, open_rx) = watch::channel(());
        let requests = ChatRequests::new(commands, open_rx, Arc::new(Runtime::new().unwrap()));
        let asked = tokio::spawn({
            let requests = requests.clone();
            async move { requests.read(1).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(open);
        let answered = tokio::time::timeout(Duration::from_secs(5), asked).await.expect("answered at once").unwrap();
        assert!(matches!(answered, Err(Error::Closed)), "{answered:?}");
        let again = tokio::time::timeout(Duration::from_secs(5), requests.read(2)).await.expect("answered at once");
        assert!(matches!(again, Err(Error::Closed)), "{again:?}");
    }
}
