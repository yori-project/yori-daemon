//! Taking one thing the chat relay held for this device: a welcome, only while
//! the machine says this home is joining that chat; what was posted to the
//! chat, opened and kept; a piece of the chat history ([`super::history`]).
//! What this home can't follow (a commit it can't take, something of an epoch
//! it missed, an item of a chat it holds nothing of, a welcome it can't join)
//! is reported. What was taken is kept and the chat's state written before
//! the step ends, and only then does the client tell the machine it took it.

use super::step::{Held, Step};
use crate::chat::{CannotFollow, Item, Passed, Posted, Standing};
use crate::session_chat::events::{Failure, Refused};
use crate::session_chat::folder::chat::chat_home::chat_failed;
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt, KeptMessage, KeptRemover};
use crate::session_chat::folder::kept_chat::unsent::{self, Became, GivenUp};
use crate::session_chat::folder::sessions::chats_record;
use crate::session_chat::folder::sessions::known;
use crate::session_chat::folder::sessions::let_in;
use yori_chat::{ChatMessage, Commit, Proposer, Received, Refusal};

/// What the machine's last status told of the session's chat, as an item
/// of it is taken.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ItemTold<'a> {
    /// The chat's id.
    pub(crate) chat: &'a [u8],
    /// The epoch the chat is in.
    pub(crate) epoch: u64,
    /// Where this home stands in it, by the machine's word.
    pub(crate) you: Standing,
    /// What a welcome is joined by itself from.
    pub(crate) admits: Admits,
}

/// What a welcome is joined by itself from, beyond what this home's
/// folder keeps: the device its letter names for the
/// session, and the device a person here accepted the offered welcome of,
/// just now.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Admits {
    pub(crate) letter: Option<[u8; 32]>,
    pub(crate) accepted_now: Option<[u8; 32]>,
}

/// What came of taking an item.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Took {
    /// Taken, and kept what there was to keep.
    Taken,
    /// Refused: nothing of it kept.
    Refused(Refused),
    /// This home can't follow the chat for it: marked, the chat
    /// given up if it held one, and the machine to be told. Not said taken.
    Reported(Option<Refused>),
    /// A welcome that came before a status saying this home is joining
    /// with it: kept by the runner until one does, not said
    /// taken, nothing of it written.
    Early,
    /// A welcome from a device the continuity rule doesn't join from by
    /// itself: offered to a person here, kept by the runner,
    /// not said taken, nothing of it written. `the_machine` when `by` is
    /// the session's machine's own device.
    Offered { by: [u8; 32], the_machine: bool },
}

impl From<Option<Refused>> for Took {
    fn from(refused: Option<Refused>) -> Took {
        refused.map_or(Took::Taken, Took::Refused)
    }
}

impl Step<'_> {
    /// Takes `item`, from the watch of the session whose chat is as `told`
    /// says (none named yet: nothing is taken): what came of it. An item
    /// at or before the last one taken is left alone: another client of
    /// this home took it.
    pub(crate) fn take(&self, item: &Item, told: Option<&ItemTold<'_>>) -> Result<Took, Failure> {
        let held = self.held()?;
        let Some(told) = told else { return Ok(Took::Early) };
        match (&item.what, held) {
            (Passed::Welcome(welcome), None) => self.join(item, welcome, told),
            (Passed::Welcome(_), Some(held)) => {
                Ok(self.is_new(&held.id, item)?.then_some(Refused::WelcomeNotExpected { order: item.order }).into())
            }
            (Passed::ToChat(bytes), Some(held)) => self.receive(held, item, bytes, told),
            (Passed::History(piece), Some(held)) => self.take_piece(&held, item, piece).map(Took::from),
            // Nothing to open it with: this home holds nothing of a chat
            // the machine says it is in, and says so; one it isn't in yet
            // passes it nothing it could open.
            (Passed::ToChat(_) | Passed::History(_), None) => match told.you {
                Standing::Inside | Standing::Behind => {
                    self.cannot_follow(told.chat, told.epoch, CannotFollow::NoState, item.order)?;
                    Ok(Took::Reported(None))
                }
                Standing::Outside { .. } | Standing::Joining { .. } => Ok(Took::Taken),
            },
        }
    }

    fn is_new(&self, chat: &[u8], item: &Item) -> Result<bool, Failure> {
        Ok(self.states.read(chat, |state| state.taken < item.order)?.unwrap_or(true))
    }

    fn receive(&self, held: Held, item: &Item, bytes: &[u8], told: &ItemTold<'_>) -> Result<Took, Failure> {
        if !self.is_new(&held.id, item)? {
            return Ok(Took::Taken);
        }
        let Held { id, mut chat } = held;
        // Passed something of a later epoch than its state: it missed a
        // commit the machine passed, and can't follow the chat from here.
        if chat.is_of_a_later_epoch(bytes) {
            drop(chat);
            return self.missed(&id, item, told);
        }
        let epoch = chat.epoch();
        let to_follow = chat.is_current_commit(bytes);
        #[cfg(feature = "test-hooks")]
        let damaged = self.damaged_for_tests(to_follow, bytes)?;
        #[cfg(feature = "test-hooks")]
        let bytes = damaged.as_deref().unwrap_or(bytes);
        let received = chat.receive(bytes);
        drop(chat);
        if let (true, Err(yori_chat::Error::Refused(why))) = (to_follow, &received) {
            return self.cannot_take(&id, item, epoch, why);
        }
        let (keep, refused) = self.what_to_keep(&id, item, received)?;
        // No state is left to mark once a commit removed this home.
        self.states.change(&id, |state| state.taken = item.order)?;
        self.finish(&id, KeptAt::Item(item.order), &keep.kept)?;
        if keep.removed {
            // Only once its leaving is kept: it took everything before it.
            self.let_go(&id, GivenUp::NeverSent)?;
        }
        Ok(refused.into())
    }

    /// The machine ordered `item`, a commit made in this home's epoch,
    /// `epoch`, as the chat's next change (it passes no other), and this
    /// home can't take it: it can't follow the chat from here, ever. It
    /// gives the chat up; what it set aside was never sent (it took
    /// everything ordered before that commit, and the machine takes
    /// nothing of an epoch past). It tells the machine, which asks the
    /// chat to remove it as one behind, and it is let in again.
    fn cannot_take(&self, chat: &[u8], item: &Item, epoch: u64, why: &Refusal) -> Result<Took, Failure> {
        // First, before anything else is written: a client that dies after
        // any write leaves the next to finish giving the chat up and tell
        // the machine ([`super::look`]); one that dies before takes the
        // commit again.
        self.cannot_follow(chat, epoch, CannotFollow::Commit, item.order)?;
        self.let_go(chat, GivenUp::Unfollowable { at: item.order })?;
        Ok(Took::Reported(Some(refused(item, why))))
    }

    /// This home was passed `item`, of a later epoch than its state of the
    /// chat `chat`: it missed a commit, and says so naming the epoch it
    /// was last told; what it set aside may have been sent (it may have
    /// missed its echo).
    fn missed(&self, chat: &[u8], item: &Item, told: &ItemTold<'_>) -> Result<Took, Failure> {
        self.cannot_follow(chat, told.epoch, CannotFollow::Missed, item.order)?;
        self.let_go(chat, GivenUp::MaybeSent)?;
        Ok(Took::Reported(None))
    }

    /// Tests only (`test-hooks`): with [`crate::session_chat::DAMAGE_NEXT_COMMIT`] in the
    /// home's chat folder, the next commit to follow comes as one this home
    /// can't take, as if a member sealed its parts badly. The file goes as
    /// it is used.
    #[cfg(feature = "test-hooks")]
    fn damaged_for_tests(&self, to_follow: bool, bytes: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        let mark = std::path::Path::new(crate::session_chat::DAMAGE_NEXT_COMMIT);
        if !to_follow || self.locked.read(mark)?.is_none() {
            return Ok(None);
        }
        self.locked.remove(mark)?;
        let mut damaged = bytes.to_vec();
        if let Some(last) = damaged.last_mut() {
            *last ^= 0xff;
        }
        Ok(Some(damaged))
    }

    /// What is kept of what the chat made of `item`, and what was refused
    /// of it.
    fn what_to_keep(
        &self,
        chat: &[u8],
        item: &Item,
        received: ChatReceived,
    ) -> Result<(Keep, Option<Refused>), Failure> {
        match received {
            Ok(received) => Ok((self.received(chat, item, received)?, None)),
            Err(yori_chat::Error::Refused(Refusal::OwnMessage)) => Ok((self.own_message(chat, item)?, None)),
            Err(yori_chat::Error::Refused(why)) => Ok((Keep::nothing(), Some(refused(item, &why)))),
            Err(other) => Err(chat_failed(other)),
        }
    }

    /// What is kept of something received, with the chat's state moved on.
    fn received(&self, chat: &[u8], item: &Item, received: Received) -> Result<Keep, Failure> {
        let kept = match received {
            Received::Message(message) => vec![kept_message(item.order, item.at, &message)],
            Received::Proposal(_) => {
                self.change(chat, |state| state.asked = true)?;
                Vec::new()
            }
            Received::Commit { commit, .. } => self.commit_taken(chat, item, &commit)?,
            Received::Removed(commit) => return Ok(Keep { kept: changes(item, &commit), removed: true }),
        };
        Ok(Keep { kept, removed: false })
    }

    /// What is kept of another's commit, or this home's own, applied: who
    /// it added and removed, and the messages it put out of reach that are
    /// this client's to settle ([`Step::out_of_reach`]).
    fn commit_taken(&self, chat: &[u8], item: &Item, commit: &Commit) -> Result<Vec<Kept>, Failure> {
        // Its epoch, before the state: whether a state is held later or
        // not, the record says the last epoch this home held.
        chats_record::record_epoch(&self.locked, &self.files, chat, commit.epoch)?;
        self.forget_removed_by_devices(commit)?;
        let removed: Vec<[u8; 32]> = commit.removed.iter().map(|removal| *removal.device.device().as_bytes()).collect();
        let added: Vec<[u8; 32]> = commit.added.iter().map(|device| *device.device().as_bytes()).collect();
        // Who this home knows there, before the state too.
        known::known_changed(&self.locked, &self.files, chat, (&added, &removed))?;
        let added_by_another = match *commit.by.device().as_bytes() == self.me() {
            true => Vec::new(),
            false => commit.added.iter().map(|device| *device.device().as_bytes()).collect(),
        };
        self.change(chat, |state| {
            state.change = None;
            state.asked = false;
            // One taken out as it was being added isn't added again; one
            // another device added first is passed the chat by that
            // device, never by this home too.
            state
                .adding
                .take_if(|adding| removed.contains(&adding.device) || added_by_another.contains(&adding.device));
            if let Some(adding) = &mut state.adding
                && commit.added.iter().any(|device| *device.device().as_bytes() == adding.device)
            {
                adding.added_at = Some(item.order);
            }
        })?;
        let out_of_reach = self.out_of_reach(chat, commit.epoch)?;
        let mut kept = changes(item, commit);
        kept.extend(unsent::never_sent(&self.locked, self.in_chat(chat), item.order, &out_of_reach)?);
        Ok(kept)
    }

    /// A device a device took out of the chat is let in by this home's
    /// record no more: only one the chat relay
    /// asked out (it fell behind, or lost its role) is.
    fn forget_removed_by_devices(&self, commit: &Commit) -> Result<(), Failure> {
        for removal in commit.removed.iter().filter(|removal| matches!(removal.asked_by, Proposer::Device(_))) {
            let device = *removal.device.device().as_bytes();
            let_in::forget(&self.locked, &self.place.machine, &self.place.session, &device)?;
        }
        Ok(())
    }

    /// This home's own message, come back ordered: a device can't open
    /// its own ciphertext, so it is kept from what was set aside when it
    /// was sealed (unless it was kept when the machine answered), or, kept
    /// as its chat was given up, that entry says where it was ordered.
    fn own_message(&self, chat: &[u8], item: &Item) -> Result<Keep, Failure> {
        let Passed::ToChat(ciphertext) = &item.what else { return Ok(Keep::nothing()) };
        let Some(sent) = self.take_set_aside(chat, ciphertext)? else { return Ok(Keep::nothing()) };
        let posted = Posted { order: item.order, at: item.at };
        if unsent::settle(&self.locked, self.in_chat(chat), &sent, Became::Ordered(posted))? {
            return Ok(Keep::nothing());
        }
        let message = sent.sealed_message(chat)?;
        Ok(Keep { kept: vec![kept_message(item.order, item.at, &message)], removed: false })
    }
}

/// What the chat made of something passed to it.
type ChatReceived = Result<Received, yori_chat::Error>;

/// What a step that received something keeps, and whether this home was
/// removed from the chat by it.
struct Keep {
    kept: Vec<Kept>,
    removed: bool,
}

impl Keep {
    fn nothing() -> Keep {
        Keep { kept: Vec::new(), removed: false }
    }
}

pub(crate) fn kept_message(order: u64, at: u64, message: &ChatMessage) -> Kept {
    Kept::Message { order, at, message: KeptMessage::of(message) }
}

/// Who a commit added and removed, as it is kept.
fn changes(item: &Item, commit: &Commit) -> Vec<Kept> {
    let (order, at) = (item.order, item.at);
    let added_by = *commit.by.device().as_bytes();
    let joined =
        commit.added.iter().map(|device| Kept::Joined { order, at, device: *device.device().as_bytes(), added_by });
    let left = commit.removed.iter().map(|removal| Kept::Left {
        order,
        at,
        device: *removal.device.device().as_bytes(),
        by: match &removal.asked_by {
            Proposer::Device(device) => KeptRemover::Device(*device.device().as_bytes()),
            Proposer::Relay => KeptRemover::Machine,
            Proposer::Newcomer => KeptRemover::Newcomer,
        },
    });
    joined.chain(left).collect()
}

pub(crate) fn refused(item: &Item, why: &Refusal) -> Refused {
    Refused::Item { order: item.order, why: why.to_string() }
}
