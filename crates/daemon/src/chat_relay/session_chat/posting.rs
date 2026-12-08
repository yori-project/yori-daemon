//! What a post to a chat becomes: the relay checks it against the chat's public
//! state, and it is held for every device it is for, or refused with the relay
//! back where it was. Of the commits made for one epoch the first stands. A
//! commit is undone when it would add a device with no role in the session, or
//! without its welcome, or by a device not an owner's, or remove a device that still has a role and
//! that neither the relay asked out nor an owner of the machine removes.
//! A device posts no proposal: the only ones are the relay's own, and
//! while one waits for its commit no message is taken. A commit that
//! adds, removes and carries nothing is refused. A message or piece
//! of history takes room on the machine ([`crate::chat_relay::machine_room`]);
//! a commit never waits for room. A message posted again is answered with
//! the place it was given, before anything else is checked.

use super::unfollowable;
use super::{Posted, Reader, Roles, SessionChat, devices_of, invalid, too_big};
use crate::chat_relay::held::To;
use crate::chat_relay::machine_room::Room;
use bytes::Bytes;
use yori_chat::{ChatRelay, Commit, Error, MessageId, Proposer, Refusal, Taken};
use yori_proto::chat::{MAX_CHAT_CHANGE, MAX_CHAT_HISTORY_PIECE, MAX_CHAT_MESSAGE};
use yori_proto::{ChatDevice, ChatPassed, ChatPost, ChatRefusal};

impl SessionChat {
    /// `from` posts `post`, with the room the machine's other chats leave:
    /// held for every device it is for, or refused with nothing changed.
    pub fn post(
        &mut self,
        from: &ChatDevice,
        post: ChatPost,
        roles: &Roles,
        room: Room,
    ) -> Result<Posted, ChatRefusal> {
        // Posted again by a client that didn't hear back: held once, and
        // answered with its place before anything else is checked. Only
        // this relay knows it took it, and its poster may be out of the
        // chat since, or the chat past its epoch: a refusal would tell
        // that client it was never sent.
        if let ChatPost::ToChat(bytes) = &post
            && let Some(posted) = self.recent.posted(&MessageId::of(bytes))
        {
            return Ok(posted);
        }
        self.in_chat(from)?;
        match post {
            ChatPost::ToChat(bytes) => self.take(from, (bytes, None), roles, room),
            ChatPost::Add { commit, welcome } => {
                too_big(&welcome, MAX_CHAT_CHANGE)?;
                self.take(from, (commit, Some(welcome)), roles, room)
            }
            ChatPost::History { to, piece } => self.pass_history(from, (to, piece), roles, room),
        }
    }

    /// Give the relay `bytes`, which `from` made for the chat, with the
    /// welcome that came with them.
    fn take(
        &mut self,
        from: &ChatDevice,
        (bytes, welcome): (Bytes, Option<Bytes>),
        roles: &Roles,
        room: Room,
    ) -> Result<Posted, ChatRefusal> {
        too_big(&bytes, MAX_CHAT_CHANGE)?;
        self.has_room_for(from, bytes.len() + welcome.as_ref().map_or(0, Bytes::len))?;
        // Nothing sealed in an epoch whose removal waits for its commit is
        // taken: the device asked out could open it.
        if !self.cold.asked.is_empty() && ChatRelay::is_sealed(&bytes) {
            return Err(ChatRefusal::CommitFirst { epoch: self.relay.epoch() });
        }
        // Refused, by the library or by this machine's rules, the relay is
        // as it was: nothing to rebuild.
        let stands = match self.relay.take_if(&bytes, |taken| may_stand(taken, &bytes, welcome, roles)) {
            Ok(stands) => stands,
            Err(error) => Err(self.refusal(error)),
        };
        match stands {
            Ok(Standing::Message) => {
                self.make_room(bytes.len(), room)?;
                let id = MessageId::of(&bytes);
                let posted = self.hold(Some(*from), To::Everyone, ChatPassed::ToChat(bytes));
                self.recent.remember(&id, posted);
                self.reads.message(posted.order, Reader::of(from, roles));
                Ok(posted)
            }
            Ok(Standing::Commit(standing)) => Ok(self.ordered(from, bytes, standing, roles)),
            Err(refusal) => Err(refusal),
        }
    }

    /// A commit the relay took and that may stand: it is the commit of its
    /// epoch, held for every device, with the welcome for the one let in.
    fn ordered(&mut self, from: &ChatDevice, commit: Bytes, standing: CommitStanding, roles: &Roles) -> Posted {
        let before = self.devices.clone();
        let made_in = standing.made_in;
        self.cold.change().relay_state = standing.state;
        match devices_of(&self.relay) {
            Ok(devices) => self.devices = devices,
            Err(why) => self.unsaved.said.push(format!("a chat's devices couldn't be read after a commit: {why}")),
        }
        let posted = self.hold(Some(*from), To::Everyone, ChatPassed::ToChat(commit));
        self.cold.change().unfollowable.ordered(made_in, posted.order, standing.by);
        for removed in before.iter().filter(|device| !self.devices.contains(device)) {
            self.holding.leaves_at(removed, posted.order);
        }
        if let Some(LetIn { device, welcome }) = standing.let_in {
            // Owed nothing from before its welcome: it could open none of it,
            // nor has it anything to read from before.
            self.holding.follow(device, posted.order);
            self.reads.let_in(Reader::of(&device, roles), posted.order);
            let cold = self.cold.change();
            cold.key_packages.remove(&device);
            cold.fetched.retain(|(_, of), _| *of != device);
            let welcome = self.hold(Some(*from), To::Device(device), ChatPassed::Welcome(welcome)).order;
            let epoch = self.relay.epoch();
            self.cold.change().unfollowable.let_in(device, unfollowable::LetIn { epoch, welcome });
        }
        // A request dies with its epoch: each is made again in the new one.
        self.cold.change().asked.clear();
        self.ask_removals(roles);
        posted
    }

    fn pass_history(
        &mut self,
        from: &ChatDevice,
        (to, piece): (ChatDevice, Bytes),
        roles: &Roles,
        room: Room,
    ) -> Result<Posted, ChatRefusal> {
        too_big(&piece, MAX_CHAT_HISTORY_PIECE)?;
        if !roles.has_role(&to) {
            return Err(ChatRefusal::NoRole { device: to });
        }
        self.in_chat(&to)?;
        self.has_room_for(from, piece.len())?;
        // A piece never lets anything go: it waits for room instead.
        if !self.fits(piece.len(), room) {
            return Err(ChatRefusal::MachineFull { most: room.others as u64 });
        }
        Ok(self.hold(Some(*from), To::Device(to), ChatPassed::History(piece)))
    }

    /// Room for a message of `bytes`: this chat's own oldest items let go
    /// until it fits, each device that hadn't taken one behind; refused
    /// `MachineFull` when the other chats alone leave no room.
    fn make_room(&mut self, bytes: usize, room: Room) -> Result<(), ChatRefusal> {
        while !self.fits(bytes, room) {
            if self.holding.len() == 0 {
                return Err(ChatRefusal::MachineFull { most: room.others as u64 });
            }
            self.drop_oldest();
        }
        Ok(())
    }

    /// Whether `bytes` more fit: within this chat's floor, or within the
    /// machine's bound with what the other chats count.
    fn fits(&self, bytes: usize, room: Room) -> bool {
        let counted = self.counted_with(bytes);
        counted == 0 || room.others + counted <= self.bounds.machine_bytes
    }

    /// Whether `more` bytes of `from`'s can be held with what the chat
    /// holds of its posts already.
    fn has_room_for(&self, from: &ChatDevice, more: usize) -> Result<(), ChatRefusal> {
        let most = self.bounds.poster_bytes;
        if self.holding.bytes_from(from) + more > most {
            return Err(ChatRefusal::HoldingTooMuch { most: u32::try_from(most).unwrap_or(u32::MAX) });
        }
        Ok(())
    }

    fn refusal(&self, error: Error) -> ChatRefusal {
        match error {
            Error::Refused(Refusal::StaleEpoch) => ChatRefusal::StaleEpoch { epoch: self.relay.epoch() },
            Error::Refused(Refusal::OutsideLifetime) => ChatRefusal::OutsideLifetime,
            Error::Refused(Refusal::SealedChange) => ChatRefusal::SealedChange,
            other => invalid(other),
        }
    }
}

/// Something the relay took that may stand.
enum Standing {
    Message,
    Commit(CommitStanding),
}

/// A commit that may stand: the relay's state from here on, and who it
/// lets in.
struct CommitStanding {
    /// The device whose chat key signed it.
    by: ChatDevice,
    /// The epoch it was made in.
    made_in: u64,
    state: Vec<u8>,
    let_in: Option<LetIn>,
}

/// The device a commit lets in, and the welcome it joins with.
struct LetIn {
    device: ChatDevice,
    welcome: Bytes,
}

/// Whether what the relay made of `bytes` may stand, by what only this
/// machine knows: its bounds, and who has a role in the session.
fn may_stand(taken: Taken, bytes: &[u8], welcome: Option<Bytes>, roles: &Roles) -> Result<Standing, ChatRefusal> {
    match taken {
        Taken::Message => {
            too_big(bytes, MAX_CHAT_MESSAGE)?;
            no_welcome(&welcome)?;
            Ok(Standing::Message)
        }
        // Passed on, one would stop every device sending until a commit
        // carried it, and a commit that carries an add nobody may make is
        // refused every time: one post would stop the chat for good.
        Taken::Proposal { .. } => Err(ChatRefusal::ProposalPosted),
        Taken::Commit { commit, state } => {
            if commit.added.is_empty() && commit.removed.is_empty() {
                return Err(ChatRefusal::EmptyCommit);
            }
            may_remove(&commit, roles)?;
            let by = *commit.by.device().as_bytes();
            let made_in = commit.epoch.saturating_sub(1);
            Ok(Standing::Commit(CommitStanding { by, made_in, state, let_in: let_in_by(&commit, welcome, roles)? }))
        }
    }
}

/// Whether `commit` may remove the devices it removes: each is one the relay
/// asked out, or has no role any more, or the commit is by a device of an owner
/// of the session's machine.
fn may_remove(commit: &Commit, roles: &Roles) -> Result<(), ChatRefusal> {
    if roles.owns_the_machine(commit.by.device().as_bytes()) {
        return Ok(());
    }
    for removal in &commit.removed {
        let device = *removal.device.device().as_bytes();
        if removal.asked_by != Proposer::Relay && roles.has_role(&device) {
            return Err(ChatRefusal::NotYoursToRemove { device });
        }
    }
    Ok(())
}

/// Who `commit` lets in: nobody, with no welcome, or one device that has
/// a role in the session, with its welcome, added by a device of an owner
/// of the session's machine (only owners invite
/// and pair, so an add by any other device is one nobody let in).
fn let_in_by(commit: &Commit, welcome: Option<Bytes>, roles: &Roles) -> Result<Option<LetIn>, ChatRefusal> {
    let added: Vec<ChatDevice> = commit.added.iter().map(|device| *device.device().as_bytes()).collect();
    match (added.as_slice(), welcome) {
        ([], None) => Ok(None),
        ([], Some(_)) => Err(ChatRefusal::NothingAdded),
        (_, _) if !roles.owns_the_machine(commit.by.device().as_bytes()) => Err(ChatRefusal::OwnersOnly),
        ([device], Some(_)) if !roles.has_role(device) => Err(ChatRefusal::NoRole { device: *device }),
        ([device], Some(welcome)) => Ok(Some(LetIn { device: *device, welcome })),
        _ => Err(ChatRefusal::WelcomeMissing),
    }
}

fn no_welcome(welcome: &Option<Bytes>) -> Result<(), ChatRefusal> {
    if welcome.is_some() { Err(ChatRefusal::NothingAdded) } else { Ok(()) }
}
