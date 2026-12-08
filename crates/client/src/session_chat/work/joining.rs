//! A home joins a chat by a welcome: only once the machine
//! says it is joining that chat with a welcome of that epoch, and by
//! itself only from a device the continuity rule names
//! ([`super::continuity`]); any other welcome is offered to a person here.
//! A welcome it can't join, or to another chat than the one the status
//! names, is reported (`Welcome`). Joined, the session's record of its
//! chats, the devices it knows there, its mark and the chat's state are
//! written, each before the next.

use super::continuity::{self, Welcome, Welcomed};
use super::step::Step;
use super::take::{ItemTold, Took, refused};
use crate::chat::{CannotFollow, Item, Standing};
use crate::session_chat::events::{Failure, Refused};
use crate::session_chat::folder::chat::chat_home::{JoinedChat, chat_failed, device_key};
use crate::session_chat::folder::chat::chat_state::JoinedBy;
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt};
use crate::session_chat::folder::sessions::chats_record::{self, How};
use crate::session_chat::folder::sessions::known::{self, Known};

impl Step<'_> {
    /// Joins the chat a welcome lets this home into, once the machine says
    /// this home is joining that chat with a welcome of that epoch:
    /// before, it is kept by the runner, nothing of it written. A welcome
    /// it can't join, or to another chat than the one the status names,
    /// is reported (`Welcome`): it can't follow the chat it was let into.
    pub(super) fn join(&self, item: &Item, welcome: &[u8], told: &ItemTold<'_>) -> Result<Took, Failure> {
        let Standing::Joining { epoch: joining } = told.you else { return Ok(Took::Early) };
        let machine = device_key(self.place.machine)?;
        let joined = match self.home.join(welcome, &machine) {
            Ok(joined) => joined,
            Err(yori_chat::Error::Refused(why)) => return self.cannot_join(item, told, Some(refused(item, &why))),
            Err(other) => return Err(chat_failed(other)),
        };
        if joined.chat.id().as_bytes() != told.chat {
            return self.cannot_join(item, told, Some(Refused::WelcomeNotExpected { order: item.order }));
        }
        // Of another add than the one the status names: kept until a status
        // names its own (this step writes none of the join).
        if joined.chat.epoch() != joining {
            return Ok(Took::Early);
        }
        // A reused id is refused before anyone is offered it.
        chats_record::may_join(&self.locked, &self.files, (told.chat, joining), item.order)?;
        let adder = *joined.added_by.device().as_bytes();
        match self.welcomed(told, adder)? {
            Welcomed::Offered { the_machine } => Ok(Took::Offered { by: adder, the_machine }),
            Welcomed::Joined { accepted } => self.keep_joined(item, joined, accepted).map(|()| Took::Taken),
        }
    }

    /// What the continuity rule makes of a welcome from `adder` into the
    /// chat `told` names.
    fn welcomed(&self, told: &ItemTold<'_>, adder: [u8; 32]) -> Result<Welcomed, Failure> {
        let known = Known::read(&self.locked, &self.files)?;
        let welcome = Welcome {
            chat: told.chat,
            adder,
            machine: self.place.machine,
            was_in_a_chat: self.was_in_a_chat(&known)?,
            letter: told.admits.letter,
            accepted_now: told.admits.accepted_now == Some(adder),
        };
        Ok(continuity::welcomed(&welcome, &known))
    }

    /// Whether this home was in a chat of the session before, by what it
    /// knows there (`known`, which names the chat it was last in) and its
    /// record of the session's chats, a damaged one among them: either
    /// alone says so.
    pub(super) fn was_in_a_chat(&self, known: &Known) -> Result<bool, Failure> {
        Ok(!known.chat.is_empty() || chats_record::held_a_chat(&self.locked, &self.files)?)
    }

    /// The welcome at `item` can't be joined: reported, not said taken.
    fn cannot_join(&self, item: &Item, told: &ItemTold<'_>, refused: Option<Refused>) -> Result<Took, Failure> {
        self.cannot_follow(told.chat, told.epoch, CannotFollow::Welcome, item.order)?;
        Ok(Took::Reported(refused))
    }

    /// Keeps the chat just joined. The session's mark goes first: one
    /// with no state behind it is no chat, so a client that dies before
    /// the state is written takes the welcome again; this home waits no
    /// more only once the state is written.
    fn keep_joined(&self, item: &Item, joined: JoinedChat, accepted: bool) -> Result<(), Failure> {
        let id = joined.chat.id().as_bytes().to_vec();
        let added_by = *joined.added_by.device().as_bytes();
        let epoch = joined.chat.epoch();
        let members = joined.chat.devices().map_err(chat_failed)?;
        let members: Vec<[u8; 32]> = members.iter().map(|device| *device.device().as_bytes()).collect();
        drop(joined);
        let machine_itself = added_by == self.place.machine;
        let how = How::Joined { by: added_by, machine_itself, accepted, order: item.order };
        chats_record::record_joined(&self.locked, &self.files, (&id, epoch), how)?;
        known::known_now(&self.locked, &self.files, &id, members)?;
        self.files.hold_chat(&self.locked, &id)?;
        self.change(&id, |state| {
            state.taken = item.order;
            state.joined = Some(JoinedBy { order: item.order, added_by, gathering: true });
            state.opened = true;
        })?;
        let me = Kept::Joined { order: item.order, at: item.at, device: self.me(), added_by };
        self.finish(&id, KeptAt::Joined(item.order), &[me])?;
        self.files.wait_no_more(&self.locked)
    }

    /// A person here accepted `device`'s welcome into the chat `chat`:
    /// known for it from then on.
    pub(crate) fn accepted(&self, chat: &[u8], device: [u8; 32]) -> Result<(), Failure> {
        known::known_accepted(&self.locked, &self.files, chat, device)
    }
}
