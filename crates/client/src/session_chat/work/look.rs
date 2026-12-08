//! Where this home stands in a session's chat, each time its machine
//! tells the chat's status, and what it does about it: makes the chat
//! when the session has none, gives key packages
//! and waits when it isn't in it, starts afresh when it was removed or the chat
//! it held is gone, and otherwise is in it. A chat this home made that was
//! never opened (its opening never answered `Done`, nor shown to it by a
//! status) is stillborn: it goes without a trace under its id, what it set
//! aside kept at the session's level ([`stillborn`]).

use super::step::{Held, Step};
use crate::chat::{CannotFollow, DeviceKey, Info, Now, Standing as ToldStanding};
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_home::chat_failed;
use crate::session_chat::folder::chat::key_packages::KeyPackages;
use crate::session_chat::folder::kept_chat::retention::{self, DialedMachine, Reach};
use crate::session_chat::folder::kept_chat::unsent::{self, GivenUp};
use crate::session_chat::folder::kept_chat::{forgotten, restart_lines};
use crate::session_chat::folder::sessions::chats_record::{self, ChatsRecord};
use crate::session_chat::folder::sessions::session_files::CannotFollowMark;
use crate::session_chat::folder::sessions::{known, let_in};
use crate::session_chat::status::{Restart, Standing};
use yori_chat::{ChatId, RelayIdentity};
use yori_proto::chat_id::{self, CHAT_ID_LEN, NEXT_LEN, Next};

/// How many key packages a home waiting to be let in gives: the most
/// the chat relay holds for a device, one for each device that may add
/// it.
const KEY_PACKAGES: usize = 8;

/// The chat's status as the machine told it, and the machines this
/// home's daemon dials as it said just before (`None` when it couldn't be
/// asked).
pub(crate) struct Told<'a> {
    pub(crate) chat: &'a Now,
    pub(crate) dialed: Option<&'a [DialedMachine]>,
}

/// What to do next.
#[derive(Debug)]
pub(crate) enum Look {
    /// The session has no chat: ask the machine to open the one this
    /// home made, `chat` (its id), with this public state.
    Open { chat: Vec<u8>, public_state: Vec<u8> },
    /// Give the machine these key packages, then wait to be let in.
    Give(Vec<Vec<u8>>),
    /// Nothing to do from here but wait.
    Stand(Standing),
    /// Tell the machine this home can't follow the chat `chat`, as `why`
    /// says, at `epoch`: it gave the chat up, or holds none of it.
    CannotFollow { chat: Vec<u8>, epoch: u64, why: CannotFollow },
    /// A commit added this home: take the welcome as it comes, or the one
    /// that came before this status said so.
    Join,
    /// In the chat: do what is due there ([`super::change`]).
    Inside,
}

impl Step<'_> {
    /// What this home does about the chat's status as told.
    pub(crate) fn look(&self, told: &Told<'_>) -> Result<Look, Failure> {
        // A chat that waits names no relay: nothing is asked of it.
        if let Now::Open { relay, .. } | Now::None { relay, .. } = told.chat {
            self.relay(relay)?;
        }
        self.upkeep(told.dialed)?;
        let next = match told.chat {
            // Nothing is asked of a chat its machine can't have back now.
            Now::Waits { why, waited } => Look::Stand(Standing::MachineWaits { why: *why, waited: *waited }),
            Now::None { relay, next } => self.look_with_none(relay, next)?,
            Now::Open { info, .. } => self.look_at(info)?,
        };
        self.flush()?;
        Ok(next)
    }

    /// The session has no chat: the one this home holds is
    /// asked to be opened again if its id begins with `next` (its open may
    /// have gone unanswered); any other is given up (stillborn if it was
    /// never opened), and a new one made, its id `next` and 16 random
    /// bytes of this home's own.
    fn look_with_none(&self, relay: &[u8], next: &Next) -> Result<Look, Failure> {
        self.finish_giving_up(None)?;
        if let Some(held) = self.held()? {
            if chat_id::opens_next(&held.id, next) {
                return Ok(Look::Open { public_state: held.chat.public_state().map_err(chat_failed)?, chat: held.id });
            }
            drop(held.chat);
            self.give_up(&held.id, GivenUp::MaybeSent)?;
        }
        let (chat, public_state) = self.create(&self.relay(relay)?, next)?;
        Ok(Look::Open { chat, public_state })
    }

    /// The session's chat is `info`: this home is in it, or not.
    fn look_at(&self, info: &Info) -> Result<Look, Failure> {
        self.finish_giving_up(Some(info))?;
        if let Some(chat) = self.files.held_chat(&self.locked)?
            && self.states.is_newer(&chat)?
        {
            return Ok(Look::Stand(Standing::NeedsUpdate));
        }
        // A status of an epoch before the one this home's state is in was
        // told before it joined (another client of the home may have,
        // since): it says nothing of where the home stands now. Told it is
        // joining, a state at that epoch or past it was joined by another
        // client of the home; one from before it is a membership the home
        // was re-added past while away.
        let still = |held: &Held| {
            info.id == held.id
                && match info.you {
                    ToldStanding::Outside { .. } => held.chat.epoch() > info.epoch,
                    ToldStanding::Joining { epoch } => held.chat.epoch() >= epoch,
                    ToldStanding::Inside | ToldStanding::Behind => true,
                }
        };
        match self.held_if(still)? {
            Some(held) => self.look_from_inside(info, held),
            None => self.look_from_outside(info),
        }
    }

    /// A client gave the chat up, unable to follow it, and may have died
    /// before its state went: this one finishes it, keeping what was set
    /// aside as the mark says. Told of another chat or none, nothing is
    /// left to tell the machine of it.
    fn finish_giving_up(&self, told: Option<&Info>) -> Result<(), Failure> {
        let Some(mark) = self.files.cannot_follow_mark(&self.locked)? else { return Ok(()) };
        if self.states.read(&mark.chat, |_| ())?.is_some() {
            self.let_go(&mark.chat, given_up_for(&mark))?;
        }
        if told.is_none_or(|info| info.id != mark.chat) {
            self.files.followed_again(&self.locked)?;
        }
        Ok(())
    }

    /// In the chat: a mark that it waited, left by a client that stopped
    /// as it joined, goes, so no welcome is taken for it again.
    fn look_from_inside(&self, info: &Info, held: Held) -> Result<Look, Failure> {
        self.files.wait_no_more(&self.locked)?;
        let epoch = held.chat.epoch();
        drop(held);
        // The machine shows this home's chat as the session's: it was
        // opened, its `Done` lost or answered `AlreadyOpen`.
        if self.states.read(&info.id, |state| state.opened)? == Some(false) {
            self.mark_opened(&info.id, epoch)?;
        }
        Ok(match info.you {
            ToldStanding::Behind => Look::Stand(Standing::Behind),
            _ => Look::Inside,
        })
    }

    /// The machine's relay identity, if it is that machine's: bound by
    /// the device key this client reached it by.
    fn relay(&self, bytes: &[u8]) -> Result<RelayIdentity, Failure> {
        let relay = RelayIdentity::from_bytes(bytes).map_err(|e| Failure::Chat(e.to_string()))?;
        if *relay.device().as_bytes() != self.place.machine {
            return Err(Failure::Chat("the machine named a chat relay that isn't its own".into()));
        }
        Ok(relay)
    }

    /// Deletes what is kept no longer: chats of sessions that ended 30
    /// days ago, key packages nobody can be added with, and what writes
    /// that died left. The session is live: its machine told its status.
    fn upkeep(&self, dialed: Option<&[DialedMachine]>) -> Result<(), Failure> {
        self.locked.remove_temps(".".as_ref())?;
        retention::mark_live(&self.locked, &self.files)?;
        self.delete_old_by(dialed)?;
        KeyPackages::new(self.locked.clone()).delete_expired(self.now)
    }

    /// Deletes what is due ([`retention::delete_old`]), by what this home's
    /// daemon said just now of the machines it dials: the session's own,
    /// reached now, never by the reach's clock. Refused once that says this
    /// home no longer dials it: nothing more is kept of it.
    fn delete_old_by(&self, dialed: Option<&[DialedMachine]>) -> Result<(), Failure> {
        let reach = dialed.map(|dialed| Reach {
            dialed,
            home: self.me(),
            reaching: self.place.machine,
            began: self.place.began,
        });
        retention::delete_old(&self.locked, self.now, reach.as_ref())?;
        match forgotten::since_began(&self.locked, &self.place.machine, self.place.began)? {
            true => Err(Failure::MachineForgotten),
            false => Ok(()),
        }
    }

    /// The chat this home holds for the session, if `still` says it is
    /// the one the machine tells of and this home is still in it. State
    /// for any other is deleted: the chat was deleted there, or this home
    /// was removed from it, and it starts afresh.
    fn held_if(&self, still: impl FnOnce(&Held) -> bool) -> Result<Option<Held>, Failure> {
        let Some(held) = self.held()? else { return Ok(None) };
        if still(&held) {
            return Ok(Some(held));
        }
        drop(held.chat);
        // It may have missed items since it last took one.
        self.give_up(&held.id, GivenUp::MaybeSent)?;
        Ok(None)
    }

    /// Gives up the chat `id` this home holds, keeping what it set aside
    /// as `how` says; one never opened is stillborn.
    fn give_up(&self, id: &[u8], how: GivenUp) -> Result<(), Failure> {
        unsent::give_up_chat(&self.locked, &self.states, self.in_chat(id), how)
    }

    /// The chat `id`, at `epoch` in this home's state, was opened, as the
    /// machine answered or showed: the session's record gains it, before
    /// the state is marked opened.
    fn mark_opened(&self, id: &[u8], epoch: u64) -> Result<(), Failure> {
        chats_record::record_opened(&self.locked, &self.files, id, epoch)?;
        known::known_now(&self.locked, &self.files, id, vec![self.me()])?;
        self.change(id, |state| state.opened = true)
    }

    /// Whether the session's chat this home holds, else the one the
    /// machine names (`told_chat`), isn't the first it had.
    pub(crate) fn restarted(&self, told_chat: Option<&[u8]>) -> Result<Option<Restart>, Failure> {
        let record = ChatsRecord::read(&self.locked, &self.files)?;
        let held = self.files.held_chat(&self.locked)?;
        Ok(restart_lines::restart_of(&record, held.as_deref().or(told_chat)))
    }

    /// Which of `waiting` this home's clients add by themselves: those its
    /// let-in record names for the session.
    pub(crate) fn adding(&self, waiting: &[DeviceKey]) -> Result<Vec<DeviceKey>, Failure> {
        let_in::every_let_in(&self.locked, &self.place.machine, &self.place.session, waiting)
    }

    /// The machine answered `Done` to the open of the chat `id`: opened,
    /// at epoch 0, as every chat opens.
    pub(crate) fn opened(&self, id: &[u8]) -> Result<(), Failure> {
        if self.states.read(id, |state| state.opened)? == Some(false) {
            self.mark_opened(id, 0)?;
        }
        self.flush()
    }

    /// A new chat of this home alone, naming the machine's relay, its id
    /// `next` and 16 random bytes this home draws (what keeps a machine
    /// from making it open a chat under an id used before): its id and
    /// public state.
    fn create(&self, relay: &RelayIdentity, next: &Next) -> Result<(Vec<u8>, Vec<u8>), Failure> {
        let mut own = [0; CHAT_ID_LEN - NEXT_LEN];
        getrandom::fill(&mut own).map_err(|e| Failure::Chat(format!("the OS gave no random numbers: {e}")))?;
        let id = chat_id::chat_id(next, &own).to_vec();
        let chat = self.home.create(relay, &ChatId::from_bytes(id.clone())).map_err(chat_failed)?;
        self.files.hold_chat(&self.locked, &id)?;
        self.files.wait_no_more(&self.locked)?;
        Ok((id, chat.public_state().map_err(chat_failed)?))
    }

    fn look_from_outside(&self, info: &Info) -> Result<Look, Failure> {
        // Gave the chat up, unable to follow it: told until the machine
        // takes it as behind, out of the chat, or tells of another.
        match (info.you, self.files.cannot_follow_of(&self.locked, &info.id)?) {
            (ToldStanding::Inside | ToldStanding::Joining { .. }, Some(mark)) => {
                return Ok(Look::CannotFollow { chat: mark.chat, epoch: mark.epoch, why: mark.why });
            }
            (_, Some(_)) => self.files.followed_again(&self.locked)?,
            (_, None) => {}
        }
        Ok(match info.you {
            ToldStanding::Outside { key_packages } if key_packages > 0 && self.files.is_waiting(&self.locked)? => {
                Look::Stand(Standing::Waiting)
            }
            ToldStanding::Outside { .. } => Look::Give(self.key_packages()?),
            ToldStanding::Joining { .. } => Look::Join,
            // In it by the machine's word, holding nothing of it.
            ToldStanding::Inside => self.cannot_follow(&info.id, info.epoch, CannotFollow::NoState, 0)?,
            ToldStanding::Behind => Look::Stand(Standing::Behind),
        })
    }

    /// This home can't follow the chat `chat`, as `why` says, at `epoch`,
    /// and holds no state of it: marked first, then the machine is told.
    pub(crate) fn cannot_follow(&self, chat: &[u8], epoch: u64, why: CannotFollow, at: u64) -> Result<Look, Failure> {
        let mark = CannotFollowMark { chat: chat.to_vec(), epoch, why, at };
        self.files.mark_cannot_follow(&self.locked, &mark)?;
        Ok(Look::CannotFollow { chat: mark.chat, epoch, why })
    }

    /// The machine knows no commit of the epoch this home said it couldn't
    /// take (`CommitUnknown`): the mark says the same epoch was missed, as
    /// the machine then takes it.
    pub(crate) fn report_as_missed(&self) -> Result<Option<CannotFollowMark>, Failure> {
        let Some(mark) = self.files.cannot_follow_mark(&self.locked)? else { return Ok(None) };
        let missed = CannotFollowMark { why: CannotFollow::Missed, ..mark };
        self.files.mark_cannot_follow(&self.locked, &missed)?;
        Ok(Some(missed))
    }

    /// New key packages, and the mark that a welcome is expected here.
    fn key_packages(&self) -> Result<Vec<Vec<u8>>, Failure> {
        self.files.wait(&self.locked)?;
        (0..KEY_PACKAGES).map(|_| self.home.key_package().map_err(chat_failed)).collect()
    }

    /// Whatever ended 30 days ago or more goes: first thing as a
    /// client opens a chat, so what it then tells as kept never outlived
    /// its time, the machine answering or not.
    pub(crate) fn delete_old(&self, dialed: Option<&[DialedMachine]>) -> Result<(), Failure> {
        self.delete_old_by(dialed)?;
        self.flush()
    }

    /// The machine didn't take the chat this home made (only an owner's
    /// device opens one): it is stillborn, and nothing set aside in it was
    /// ever sent, the machine never having had the chat.
    pub(crate) fn discard(&self) -> Result<(), Failure> {
        self.give_up_held(GivenUp::NeverSent)
    }

    /// Gives up the chat this home holds in the session, if it holds one,
    /// keeping what was set aside as `how` says (stillborn: as never sent).
    fn give_up_held(&self, how: GivenUp) -> Result<(), Failure> {
        match self.files.held_chat(&self.locked)? {
            Some(id) => self.give_up(&id, how),
            None => Ok(()),
        }
    }

    /// This home's role in every session of the machine is over (it was
    /// cut off, or the machine has a new device key): every chat of it is
    /// given up, and every session of it ended (machine-wide).
    pub(crate) fn machine_gone(&self) -> Result<(), Failure> {
        retention::machine_gone(&self.locked, &self.states, &self.place.machine, self.now)
    }

    /// This home's role in the session is over: the chat's state goes
    /// now, what was kept 30 days on. The machine may have taken what was
    /// set aside, and passed it on, before this home took its echo: each
    /// may have been sent.
    pub(crate) fn session_gone(&self) -> Result<(), Failure> {
        retention::membership_over(&self.locked, &self.states, &self.files, self.now)
    }
}

/// How what was set aside is kept as a chat this home can't follow goes:
/// it took everything ordered before a commit it can't take (never sent);
/// it may have missed its echo otherwise.
pub(crate) fn given_up_for(mark: &CannotFollowMark) -> GivenUp {
    match mark.why {
        CannotFollow::Commit => GivenUp::Unfollowable { at: mark.at },
        CannotFollow::Missed | CannotFollow::NoState | CannotFollow::Welcome => GivenUp::MaybeSent,
    }
}
