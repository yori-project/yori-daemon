//! Telling the caller: what the runner has to say
//! waits in [`super::untold::Untold`], and is sent one event at a time as
//! the caller has room in its queue, so the runner never waits on a
//! caller that doesn't read, and what waits for one stays a few events
//! however long the chat runs. What was kept is read from the home's
//! kept chat as it is told, never held for the caller beyond one read.

use super::{Command, Runner, Stop};
use crate::Error;
use crate::chat::{End, Refusal};
use crate::session_chat::events::{ChatEvent, Entry};
use tokio::sync::mpsc::{self, OwnedPermit, error::SendError};

/// The most files of the kept chat read at once to be told: what was
/// read is held until it is.
const MOST_FILES_READ: usize = 16;

/// Room for one more event in the caller's queue, or the caller is gone.
pub(super) type Room = Result<OwnedPermit<ChatEvent>, SendError<()>>;

impl Runner {
    /// Room for one more event, once the caller has some.
    pub(super) async fn room(events: mpsc::Sender<ChatEvent>) -> Room {
        events.reserve_owned().await
    }

    /// Tells the next event that waits, now that the caller has room for
    /// it: what was kept is read from the kept chat first, so it is told
    /// before what followed it.
    pub(super) async fn tell_next(&mut self, room: Room) -> Result<(), Stop> {
        let room = room.map_err(|_| Stop::Dropped)?;
        while self.untold.wants_entries() {
            let (entries, more) = self.read_kept().await?;
            self.untold.read(entries, more);
        }
        if let Some(event) = self.untold.next() {
            room.send(event);
        }
        Ok(())
    }

    /// Once the runner stopped, having said why: what waits is told as
    /// the caller has room, and anything asked meanwhile is answered by
    /// the chat being over (dropped: [`Error::Closed`]).
    pub(super) async fn tell_the_rest(mut self, mut commands: mpsc::Receiver<Command>) {
        while !self.untold.is_empty() {
            tokio::select! {
                room = Runner::room(self.events.clone()) => match self.tell_next(room).await {
                    Ok(()) => {}
                    // The kept chat can't be read: the failure is told after the end.
                    Err(Stop::Told) => self.untold.unreadable(),
                    Err(Stop::Dropped) => return,
                },
                command = commands.recv() => if command.is_none() {
                    return;
                },
            }
        }
    }

    /// Says `event` to the caller as soon as it has room; never waits.
    pub(super) fn tell(&mut self, event: ChatEvent) -> Result<(), Stop> {
        if self.events.is_closed() {
            return Err(Stop::Dropped);
        }
        self.untold.tell(event);
        Ok(())
    }

    /// Something was kept, by this client or another of the home: told
    /// from the kept chat.
    pub(super) fn tell_kept(&mut self) {
        self.untold.kept();
    }

    /// The next entries of the kept chat this runner hasn't read, and
    /// whether files are left unread.
    pub(super) async fn read_kept(&mut self) -> Result<(Vec<Entry>, bool), Stop> {
        let reader = std::mem::take(&mut self.reader);
        let (reader, read) = self
            .step(move |step| {
                let mut reader = reader;
                let read = step.kept_next(&mut reader, MOST_FILES_READ)?;
                Ok((reader, read))
            })
            .await?;
        self.reader = reader;
        Ok(read)
    }

    /// A request refused for good ends the chat. Requests name the
    /// session by its id, so `NoSession` means this home's role in it is
    /// over, and gives the chat up as the session's end does.
    pub(super) async fn end_refused(&mut self, refusal: Refusal) -> Result<(), Stop> {
        if refusal == Refusal::NoSession {
            return self.on_end(End::NoSession).await;
        }
        self.tell(ChatEvent::Ended(End::Refused(refusal)))?;
        Err(Stop::Told)
    }

    pub(super) fn end_failed(&mut self, error: Error) -> Result<(), Stop> {
        self.tell(ChatEvent::Ended(End::Failed(error)))?;
        Err(Stop::Told)
    }
}
