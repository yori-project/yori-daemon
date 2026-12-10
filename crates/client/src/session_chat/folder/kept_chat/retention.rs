//! How long a session's chat is kept: 30 days from the earlier of when
//! this home learned the
//! session ended and when a client of this home last reached its machine
//! (as this home's daemon says it, asked each time: never an old copy),
//! whichever comes first. A session is known to have ended only by its
//! machine's typed signals: when is written in the session's `gone`
//! file. A listing of this home's sessions that lacks it says nothing: a
//! session just granted, or kept while its holders don't answer, may be
//! missing from one. What is due is deleted whenever a client looks at a
//! chat. Forgetting a machine deletes its sessions' chats at once,
//! what was set aside in them and their stillborn messages among it, and
//! so does finding that this home's daemon no longer dials it.

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::ChatStates;
use crate::session_chat::folder::chat::chat_state::chat_folder;
use crate::session_chat::folder::chat_folder::{Locked, unhex};
use crate::session_chat::folder::kept_chat::forgotten;
use crate::session_chat::folder::kept_chat::given_up::InChat;
use crate::session_chat::folder::kept_chat::unsent::{self, GivenUp};
use crate::session_chat::folder::sessions::let_in;
use crate::session_chat::folder::sessions::session_files::{KeptSession, SessionFiles, every_session, sessions_of};
use yori_chat::Time;

/// How long a chat is kept after its session ended, or after its machine
/// was last reached.
pub(crate) const KEPT_AFTER_SESSION: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

/// A machine this home's daemon dials, as it said just now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DialedMachine {
    /// Its device key.
    pub(crate) key: [u8; 32],
    /// How long ago a client of this home last reached it: `None` when
    /// it never was, or the daemon doesn't keep it.
    pub(crate) reached_ago: Option<std::time::Duration>,
}

/// What this home's daemon said of the machines it dials, read just
/// before a step: never a copy kept from before, so a machine reached
/// since is never deleted by an old reach.
pub(crate) struct Reach<'a> {
    /// Every machine it dials.
    pub(crate) dialed: &'a [DialedMachine],
    /// This home's own machine, whose sessions it reaches on its own
    /// socket, never dialed.
    pub(crate) home: [u8; 32],
    /// The session's own machine, reached now: never deleted by the
    /// reach's clock.
    pub(crate) reaching: [u8; 32],
    /// When the client that read it began its work on the chat: it was
    /// read after then.
    pub(crate) began: Time,
}

impl Reach<'_> {
    /// Whether this home no longer dials `machine`: it was forgotten.
    fn forgot(&self, machine: &[u8; 32]) -> bool {
        *machine != self.home && !self.dialed.iter().any(|dialed| dialed.key == *machine)
    }

    /// Whether a client of this home last reached `machine`
    /// [`KEPT_AFTER_SESSION`] ago or longer.
    fn reached_long_ago(&self, machine: &[u8; 32]) -> bool {
        let dialed = self.dialed.iter().find(|dialed| dialed.key == *machine);
        *machine != self.reaching && dialed.and_then(|d| d.reached_ago).is_some_and(|ago| ago >= KEPT_AFTER_SESSION)
    }

    /// Whether `machine`'s sessions are deleted by what was read.
    fn deletes(&self, machine: &[u8; 32]) -> bool {
        self.forgot(machine) || self.reached_long_ago(machine)
    }
}

/// The session ended, or this home has no role in it any more: its kept
/// chat goes [`KEPT_AFTER_SESSION`] from the first time that was known.
pub(crate) fn mark_gone(locked: &Locked, session: &SessionFiles, now: Time) -> Result<(), Failure> {
    if locked.read(&session.gone())?.is_some() || locked.names(session.folder())?.is_empty() {
        return Ok(());
    }
    locked.write(&session.gone(), &now.unix_millis().to_be_bytes())
}

/// The session is there, whatever was known before.
pub(crate) fn mark_live(locked: &Locked, session: &SessionFiles) -> Result<(), Failure> {
    locked.remove(&session.gone())
}

/// This home's role in the session `files` keep is over:
/// one rule, whichever typed signal said so (the session's end or the
/// role's loss told on a watch, a watch or request by the session's id
/// refused `NoSession`, or the machine cutting this home off). Its chat
/// is given up, what was set aside kept as may not have been sent (a chat
/// never opened stillborn), its waiting mark removed, and the session
/// marked ended. A chat state a later release wrote is left
/// as it is, saying so in its own steps.
pub(crate) fn membership_over(
    locked: &Locked,
    states: &ChatStates,
    files: &SessionFiles,
    now: Time,
) -> Result<(), Failure> {
    if let Some(chat) = files.held_chat(locked)?
        && !states.is_newer(&chat)?
    {
        unsent::give_up_chat(locked, states, InChat { files, chat: &chat }, GivenUp::MaybeSent)?;
    }
    files.wait_no_more(locked)?;
    mark_gone(locked, files, now)
}

/// This home's role in every session of `machine` is over (it was cut
/// off, or it has a new device key, whose chats are new): as
/// [`membership_over`] says, for each.
pub(crate) fn machine_gone(locked: &Locked, states: &ChatStates, machine: &[u8; 32], now: Time) -> Result<(), Failure> {
    for session in sessions_of(locked, machine)? {
        membership_over(locked, states, &session, now)?;
    }
    Ok(())
}

/// `machine` is forgotten, at `now`: every session of it deleted at
/// once, what was set aside in it and its stillborn messages among it,
/// from outside a step (the folder locked), and marked so a client still
/// at work on one of its chats writes no more ([`forgotten`]).
pub(crate) fn machine_forgotten(home: &std::path::Path, machine: &[u8; 32], now: Time) -> Result<(), Failure> {
    let locked = crate::session_chat::folder::chat_folder::ChatFolder::open(home)?.lock()?;
    forgotten::mark(&locked, machine, now)?;
    let (forgotten, kept): (Vec<KeptSession>, Vec<KeptSession>) =
        every_session(&locked)?.into_iter().partition(|session| session.machine == *machine);
    delete_sessions(&locked, &forgotten, &kept)?;
    let_in::machine_forgotten(&locked, machine)
}

/// Deletes every chat whose session ended [`KEPT_AFTER_SESSION`] ago or
/// longer, and, by what this home's daemon said just now (`reach`, when
/// it could be asked), those of a machine a client of this home last
/// reached that long ago and those of a machine it no longer dials (marked
/// forgotten, as forgetting it does): what was kept of each, the devices
/// let into it, and its chats' state and sent counters, unless a session
/// still kept holds them too.
pub(crate) fn delete_old(locked: &Locked, now: Time, reach: Option<&Reach<'_>>) -> Result<(), Failure> {
    let (mut old, mut kept) = (Vec::new(), Vec::new());
    for session in every_session(locked)? {
        match gone_long(locked, &session.files, now)? || reach.is_some_and(|reach| reach.deletes(&session.machine)) {
            true => old.push(session),
            false => kept.push(session),
        }
    }
    if let Some(reach) = reach {
        mark_forgotten(locked, reach, &old, now)?;
    }
    delete_sessions(locked, &old, &kept)
}

/// Marks every machine `reach` says this home no longer dials, of `old`
/// and the session's own, forgotten; and lets go of the marks of those
/// dialed again since.
fn mark_forgotten(locked: &Locked, reach: &Reach<'_>, old: &[KeptSession], now: Time) -> Result<(), Failure> {
    let machines = old.iter().map(|session| &session.machine).chain([&reach.reaching]);
    for machine in machines.filter(|machine| reach.forgot(machine)) {
        forgotten::mark(locked, machine, now)?;
        let_in::machine_forgotten(locked, machine)?;
    }
    forgotten::dialed_again(locked, |machine| !reach.forgot(machine), reach.began)
}

/// Deletes each of `old`, keeping every chat one of `kept` holds too.
fn delete_sessions(locked: &Locked, old: &[KeptSession], kept: &[KeptSession]) -> Result<(), Failure> {
    let mut held_still = Vec::new();
    for session in kept {
        held_still.extend(chats_of(locked, &session.files)?);
    }
    for session in old {
        delete_session(locked, session, &held_still)?;
    }
    Ok(())
}

/// Deletes `session`'s folder, the devices let into it, and the files of
/// each chat it holds that isn't among `held_still`.
fn delete_session(locked: &Locked, session: &KeptSession, held_still: &[Vec<u8>]) -> Result<(), Failure> {
    for chat in chats_of(locked, &session.files)? {
        if !held_still.contains(&chat) {
            locked.remove(&chat_folder(&chat))?;
        }
    }
    let_in::session_deleted(locked, &session.machine, &session.session)?;
    locked.remove(session.files.folder())
}

/// The chats `session` holds or keeps.
fn chats_of(locked: &Locked, session: &SessionFiles) -> Result<Vec<Vec<u8>>, Failure> {
    let kept = locked.names(&session.kept())?.into_iter().filter_map(|name| unhex(&name));
    Ok(kept.chain(session.held_chat(locked)?).collect())
}

/// Whether `session` ended 30 days ago or longer. When it ended that
/// can't be read is written again as now: it ended, and is kept 30 days
/// from here.
fn gone_long(locked: &Locked, session: &SessionFiles, now: Time) -> Result<bool, Failure> {
    let Some(bytes) = locked.read(&session.gone())? else { return Ok(false) };
    let Ok(since) = <[u8; 8]>::try_from(bytes.as_slice()) else {
        locked.write(&session.gone(), &now.unix_millis().to_be_bytes())?;
        return Ok(false);
    };
    let kept_for = u64::try_from(KEPT_AFTER_SESSION.as_millis()).unwrap_or(u64::MAX);
    Ok(now.unix_millis().saturating_sub(u64::from_be_bytes(since)) >= kept_for)
}

#[cfg(test)]
mod tests {
    use super::{
        DialedMachine, KEPT_AFTER_SESSION, Reach, delete_old, machine_forgotten, machine_gone, mark_gone, mark_live,
    };
    use crate::session_chat::folder::chat::chat_state::{ChatStates, chat_folder};
    use crate::session_chat::folder::chat_folder::{ChatFolder, Locked};
    use crate::session_chat::folder::kept_chat::forgotten;
    use crate::session_chat::folder::kept_chat::kept::{self, Kept, KeptAt};
    use crate::session_chat::folder::sessions::let_in::{self, LetIn};
    use crate::session_chat::folder::sessions::session_files::SessionFiles;
    use crate::session_chat::scratch::ScratchHome;
    use yori_chat::Time;

    const MACHINE: [u8; 32] = [7; 32];
    const DAY: u64 = 24 * 60 * 60 * 1000;
    const START: u64 = 1_000 * DAY;

    /// This home's own machine, never dialed.
    const HOME: [u8; 32] = [1; 32];

    /// `machine`, reached `days` ago.
    fn reached(machine: [u8; 32], days: u64) -> DialedMachine {
        DialedMachine { key: machine, reached_ago: Some(std::time::Duration::from_millis(days * DAY)) }
    }

    /// What the daemon said of `dialed`, read by a client at work on a
    /// chat of `reaching`'s that began at day 0.
    fn reach(dialed: &[DialedMachine], reaching: [u8; 32]) -> Reach<'_> {
        Reach { dialed, home: HOME, reaching, began: at(0, 0) }
    }

    fn at(days: u64, millis: u64) -> Time {
        Time::from_unix_millis(START + days * DAY + millis)
    }

    /// `session` keeps a step of `chat`, whose counter is kept too.
    fn keeps(locked: &Locked, session: &SessionFiles, chat: &[u8]) {
        let joined = Kept::Joined { order: 1, at: 1, device: [1; 32], added_by: [2; 32] };
        kept::keep(locked, session, chat, KeptAt::Item(1), &[joined]).unwrap();
        locked.write(&chat_folder(chat).join("sent"), &[0; 8]).unwrap();
    }

    fn kept_any(locked: &Locked, session: &SessionFiles) -> bool {
        !locked.names(&session.kept()).unwrap().is_empty()
    }

    #[test]
    fn a_chat_is_kept_as_long_as_its_session_lives_then_30_days_and_its_files_while_another_holds_them() {
        let home = ScratchHome::new();
        let locked = std::sync::Arc::new(ChatFolder::open(&home.0).unwrap().lock().unwrap());
        let (live, ended) = (SessionFiles::of(&MACHINE, "#1"), SessionFiles::of(&MACHINE, "#2"));
        keeps(&locked, &live, b"shared");
        keeps(&locked, &ended, b"shared");
        keeps(&locked, &ended, b"its own");
        assert_eq!(KEPT_AFTER_SESSION.as_millis(), u128::from(30 * DAY));

        // #2 ended then.
        mark_gone(&locked, &ended, at(0, 0)).unwrap();
        delete_old(&locked, at(29, DAY - 1), None).unwrap();
        assert!(kept_any(&locked, &ended), "kept 30 days");
        // Known again to have ended later: still from when it was first.
        mark_gone(&locked, &ended, at(10, 0)).unwrap();
        delete_old(&locked, at(30, 0), None).unwrap();
        assert!(locked.names(ended.folder()).unwrap().is_empty(), "deleted 30 days on");
        assert_eq!(locked.read(&chat_folder(b"its own").join("sent")).unwrap(), None, "its chat's files too");
        assert!(locked.read(&chat_folder(b"shared").join("sent")).unwrap().is_some(), "not one #1 holds");
        assert!(kept_any(&locked, &live), "a live session's is kept");
    }

    #[test]
    fn a_session_told_live_again_is_kept_however_long_ago_it_was_thought_to_have_ended() {
        let home = ScratchHome::new();
        let locked = std::sync::Arc::new(ChatFolder::open(&home.0).unwrap().lock().unwrap());
        let session = SessionFiles::of(&MACHINE, "#1");
        keeps(&locked, &session, b"a chat");
        // Its role was lost, then given back: its machine tells its status again.
        mark_gone(&locked, &session, at(0, 0)).unwrap();
        mark_live(&locked, &session).unwrap();
        delete_old(&locked, at(400, 0), None).unwrap();
        assert!(kept_any(&locked, &session));
    }

    #[test]
    fn a_machine_reached_no_more_ends_its_sessions_and_an_unreadable_end_is_written_again() {
        let home = ScratchHome::new();
        let locked = std::sync::Arc::new(ChatFolder::open(&home.0).unwrap().lock().unwrap());
        let (one, two) = (SessionFiles::of(&MACHINE, "#1"), SessionFiles::of(&MACHINE, "#2"));
        keeps(&locked, &one, b"one");
        keeps(&locked, &two, b"two");
        machine_gone(&locked, &ChatStates::new(locked.clone()), &MACHINE, at(0, 0)).unwrap();
        locked.write(&two.gone(), b"garbled").unwrap();
        delete_old(&locked, at(30, 0), None).unwrap();
        assert!(locked.names(one.folder()).unwrap().is_empty(), "every session of it ended");
        assert!(kept_any(&locked, &two), "one whose end can't be read is kept 30 days from now");
        delete_old(&locked, at(60, 0), None).unwrap();
        assert!(locked.names(two.folder()).unwrap().is_empty());
    }

    #[test]
    fn a_session_of_a_machine_not_reached_for_30_days_is_deleted_by_what_the_daemon_says_now() {
        let home = ScratchHome::new();
        let locked = std::sync::Arc::new(ChatFolder::open(&home.0).unwrap().lock().unwrap());
        let (away, other) = (SessionFiles::of(&MACHINE, "#1"), SessionFiles::of(&[8; 32], "#1"));
        keeps(&locked, &away, b"away");
        keeps(&locked, &other, b"other");
        // Its session lives; nobody's client has reached it for 29 days.
        let said = [reached(MACHINE, 29), reached([8; 32], 400)];
        delete_old(&locked, at(400, 0), Some(&reach(&said, [8; 32]))).unwrap();
        assert!(kept_any(&locked, &away), "kept 30 days from the last reach");
        assert!(kept_any(&locked, &other), "the session's own machine, reached now, is never deleted so");
        // An old copy would say 30 days now; the daemon says it was reached since.
        let said = [reached(MACHINE, 0), reached([8; 32], 0)];
        delete_old(&locked, at(401, 0), Some(&reach(&said, [8; 32]))).unwrap();
        assert!(kept_any(&locked, &away), "a machine reached since keeps its chats");
        let said = [reached(MACHINE, 30), reached([8; 32], 0)];
        delete_old(&locked, at(402, 0), Some(&reach(&said, [8; 32]))).unwrap();
        assert!(locked.names(away.folder()).unwrap().is_empty(), "deleted 30 days on");
        assert!(kept_any(&locked, &other));
        let unknown = [DialedMachine { key: [8; 32], reached_ago: None }];
        delete_old(&locked, at(800, 0), Some(&reach(&unknown, MACHINE))).unwrap();
        assert!(kept_any(&locked, &other), "no reach known deletes nothing by that clock");
    }

    #[test]
    fn a_machine_the_daemon_no_longer_dials_has_its_sessions_deleted_and_marked_forgotten_but_never_the_homes_own() {
        let home = ScratchHome::new();
        let locked = std::sync::Arc::new(ChatFolder::open(&home.0).unwrap().lock().unwrap());
        let (gone, own) = (SessionFiles::of(&MACHINE, "#1"), SessionFiles::of(&HOME, "#1"));
        keeps(&locked, &gone, b"gone");
        keeps(&locked, &own, b"own");
        // The daemon couldn't be asked: nothing is deleted for it.
        delete_old(&locked, at(1, 0), None).unwrap();
        assert!(kept_any(&locked, &gone));
        delete_old(&locked, at(1, 0), Some(&reach(&[], HOME))).unwrap();
        assert!(locked.names(gone.folder()).unwrap().is_empty(), "a machine no longer dialed keeps nothing");
        assert!(kept_any(&locked, &own), "this home's own machine is never dialed");
        assert!(forgotten::since_began(&locked, &MACHINE, at(0, 0)).unwrap(), "not marked forgotten");
        // Dialed again, read by a client that began after: no longer marked.
        let dialed = [reached(MACHINE, 0)];
        delete_old(&locked, at(2, 0), Some(&Reach { began: at(1, 1), ..reach(&dialed, HOME) })).unwrap();
        assert!(!forgotten::since_began(&locked, &MACHINE, at(0, 0)).unwrap(), "still marked");
    }

    #[test]
    fn a_machine_forgotten_has_its_sessions_deleted_at_once_with_what_was_set_aside_and_stillborn() {
        let home = ScratchHome::new();
        let (forgotten, other) = (SessionFiles::of(&MACHINE, "#1"), SessionFiles::of(&[8; 32], "#1"));
        {
            let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
            keeps(&locked, &forgotten, b"forgotten");
            keeps(&locked, &other, b"other");
            locked.write(&forgotten.folder().join("stillborn").join("00000000000000000001-g01"), b"x").unwrap();
        }
        let_in::let_in(&home.0, LetIn::as_owner(MACHINE, LIN)).unwrap();
        let_in::let_in(&home.0, LetIn::as_owner([8; 32], LIN)).unwrap();
        machine_forgotten(&home.0, &MACHINE, at(0, 0)).unwrap();
        let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        assert!(locked.names(forgotten.folder()).unwrap().is_empty(), "kept 30 days on, not deleted at once");
        assert_eq!(locked.read(&chat_folder(b"forgotten").join("sent")).unwrap(), None);
        assert!(kept_any(&locked, &other), "another machine's sessions are kept");
        assert!(!lets_in(&locked, MACHINE), "a device let into every session of it is let in still");
        assert!(lets_in(&locked, [8; 32]), "another machine's let in forgotten");
    }

    #[test]
    fn a_machine_the_daemon_no_longer_dials_lets_nobody_in_any_more() {
        let home = ScratchHome::new();
        let_in::let_in(&home.0, LetIn::as_owner(MACHINE, LIN)).unwrap();
        let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        keeps(&locked, &SessionFiles::of(&MACHINE, "#1"), b"gone");
        delete_old(&locked, at(1, 0), Some(&reach(&[], HOME))).unwrap();
        assert!(!lets_in(&locked, MACHINE), "a device let into every session of it is let in still");
    }

    /// A device paired with this home: let into every session of the
    /// machine it was let in on.
    const LIN: [u8; 32] = [2; 32];

    /// Whether this home still lets [`LIN`] into a session of `machine`
    /// it never chatted in.
    fn lets_in(locked: &Locked, machine: [u8; 32]) -> bool {
        let_in::first_let_in(locked, &machine, "#5", &[LIN]).unwrap().is_some()
    }
}
