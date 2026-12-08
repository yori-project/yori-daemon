//! What a home keeps of the messages it set aside in a chat and gives up:
//! sealed, sent, and not seen ordered, so none goes without a word. How sure it
//! can be that one was never sent depends on how it came to give them up
//! ([`GivenUp`]). Which client settles one is here too: the client that sealed
//! it while it runs, any once it ended.
//!
//! Every one is kept as its chat's state goes, a running client's too,
//! as one entry under its [`MessageId`]. Whatever later shows what became
//! of it ([`Became`]: its post's answer, its echo, a change past its
//! epoch, the chat history passed on to the home let in again) changes
//! that same entry ([`settle`]), and nothing else keeps it: so none is
//! lost whichever client dies when, and none is kept twice.

use crate::chat::Posted;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::{ChatStates, Posting, Unordered};
use crate::session_chat::folder::chat_folder::Locked;
use crate::session_chat::folder::clients::{self, ClientId};
use crate::session_chat::folder::kept_chat::given_up::{self, Answer, GivenUpKept, InChat};
use crate::session_chat::folder::kept_chat::kept::{self, Kept, KeptAt, KeptMessage, KeptNumbers};
use crate::session_chat::folder::kept_chat::stillborn;
use yori_chat::MessageId;

/// How sure a home is that a message it gave up was never sent.
#[derive(Clone, Copy, Debug)]
pub(crate) enum GivenUp {
    /// It took every item the chat relay ordered before (the commit that
    /// removed it from the chat), or the relay never had the chat.
    NeverSent,
    /// It may have missed items, their echoes among them (told it is out
    /// of the chat, its session or its role there gone, or a new device
    /// key): it may have been sent.
    MaybeSent,
    /// It took every item before the commit at `at`, which it can't take,
    /// whatever its state says it took: none was sent, and each is kept after
    /// that commit.
    Unfollowable { at: u64 },
}

/// What became of a message this home set aside, as something showed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Became {
    /// The chat relay ordered it there: its post was answered so, or its
    /// echo came back.
    Ordered(Posted),
    /// The chat relay never took it: it refused its first post (it had
    /// never been given those bytes), or the chat moved past its epoch
    /// while this home took everything in order.
    NeverSent,
}

/// The chat `in_chat` is given up: what it set aside is kept as `how`
/// says ([`keep_given_up`]), then its state is deleted, and its session
/// holds no chat.
pub(crate) fn give_up(locked: &Locked, states: &ChatStates, in_chat: InChat<'_>, how: GivenUp) -> Result<(), Failure> {
    keep_given_up(locked, states, in_chat, how)?;
    states.delete(in_chat.chat)?;
    in_chat.files.hold_no_chat(locked)
}

/// The chat `in_chat` is given up as [`give_up`] says, unless this home
/// made it and it was never opened: then it is stillborn
/// ([`stillborn::give_up`]), nothing left under its id.
pub(crate) fn give_up_chat(
    locked: &Locked,
    states: &ChatStates,
    in_chat: InChat<'_>,
    how: GivenUp,
) -> Result<(), Failure> {
    match states.read(in_chat.chat, |state| state.opened)? {
        Some(false) => stillborn::give_up(locked, states, in_chat.files, in_chat.chat),
        _ => give_up(locked, states, in_chat, how),
    }
}

/// The chat's state is about to go: everything it set aside is kept,
/// after the last item taken, as `how` says, each under its id; a running
/// client's too, which whatever shows what became of it settles. One kept
/// already at its place (a client died after keeping it and before
/// writing the state) is kept no more. One kept so already (a client
/// that gave the chat up died before its state went) is left as it was,
/// unless it was maybe not sent and this home is sure now that it wasn't.
pub(crate) fn keep_given_up(
    locked: &Locked,
    states: &ChatStates,
    in_chat: InChat<'_>,
    how: GivenUp,
) -> Result<(), Failure> {
    let set_aside = states.read(in_chat.chat, |state| (state.taken, state.unordered.clone()))?;
    let Some((taken, unordered)) = set_aside.filter(|(_, unordered)| !unordered.is_empty()) else { return Ok(()) };
    let after = match how {
        GivenUp::Unfollowable { at } => at,
        GivenUp::NeverSent | GivenUp::MaybeSent => taken,
    };
    let mut giving = Giving { after, how, kept: KeptNumbers::of(in_chat.files, in_chat.chat) };
    unordered.iter().try_for_each(|sent| give_up_one(locked, in_chat, sent, &mut giving))
}

/// How a chat's set-aside messages are given up.
struct Giving<'a> {
    /// The last item taken.
    after: u64,
    how: GivenUp,
    /// What the chat keeps already, other than in given-up entries.
    kept: KeptNumbers<'a>,
}

fn give_up_one(locked: &Locked, in_chat: InChat<'_>, sent: &Unordered, giving: &mut Giving<'_>) -> Result<(), Failure> {
    // One the relay refused as stale it never took, however this home
    // gives the chat up.
    let sure = matches!(sent.posting, Posting::SealAgain { .. })
        || matches!(giving.how, GivenUp::NeverSent | GivenUp::Unfollowable { .. });
    let id = MessageId::of(&sent.ciphertext);
    match given_up::given_up(locked, in_chat, &id, &mut giving.kept)? {
        Some(GivenUpKept::Unsure { after, message }) if sure => {
            given_up::answer(locked, in_chat, &id, Answer { at: after, kept: Kept::NotSent { after, message } })
        }
        Some(GivenUpKept::KeptElsewhere) => given_up::settled_elsewhere(locked, in_chat, &id),
        Some(GivenUpKept::Unsure { .. } | GivenUpKept::Settled) => Ok(()),
        None => {
            let message = message_of(in_chat.chat, sent)?;
            if giving.kept.hold(locked, &message)? {
                return Ok(());
            }
            let after = giving.after;
            let kept = if sure { Kept::NotSent { after, message } } else { Kept::MaybeNotSent { after, message } };
            given_up::keep_given_up(locked, in_chat, &id, kept)
        }
    }
}

/// Something showed what became of `sent`. If it was kept as its chat
/// was given up, that entry says so from now on, in place, unless it was
/// settled before: then nothing more is to be kept of it (`true`). If it
/// wasn't (`false`), whoever learnt it keeps it its own way: the message
/// left those set aside before the chat's state went, or never did. One
/// kept already elsewhere is settled so ([`given_up::given_up`]).
pub(crate) fn settle(locked: &Locked, in_chat: InChat<'_>, sent: &Unordered, became: Became) -> Result<bool, Failure> {
    settle_with(locked, in_chat, sent, became, &mut KeptNumbers::of(in_chat.files, in_chat.chat))
}

/// As [`settle`], `kept` what the chat keeps elsewhere, read once for all
/// the messages a step settles.
fn settle_with(
    locked: &Locked,
    in_chat: InChat<'_>,
    sent: &Unordered,
    became: Became,
    kept: &mut KeptNumbers<'_>,
) -> Result<bool, Failure> {
    let id = MessageId::of(&sent.ciphertext);
    let (after, message) = match given_up::given_up(locked, in_chat, &id, kept)? {
        None => return Ok(false),
        Some(GivenUpKept::Settled) => return Ok(true),
        Some(GivenUpKept::KeptElsewhere) => return given_up::settled_elsewhere(locked, in_chat, &id).map(|()| true),
        Some(GivenUpKept::Unsure { after, message }) => (after, message),
    };
    let answer = match became {
        Became::Ordered(posted) => {
            Answer { at: posted.order, kept: Kept::Message { order: posted.order, at: posted.at, message } }
        }
        Became::NeverSent => Answer { at: after, kept: Kept::NotSent { after, message } },
    };
    given_up::answer(locked, in_chat, &id, answer)?;
    Ok(true)
}

/// Keeps each of `gone`, set aside in the chat and never sent (the chat
/// moved past its epoch, and this home took all the relay ordered of
/// it), after the item `after`: in place, those kept as their chat was
/// given up.
pub(crate) fn keep_never_sent(
    locked: &Locked,
    in_chat: InChat<'_>,
    after: u64,
    gone: &[Unordered],
) -> Result<(), Failure> {
    let mut kept = KeptNumbers::of(in_chat.files, in_chat.chat);
    for sent in gone {
        if settle_with(locked, in_chat, sent, Became::NeverSent, &mut kept)? {
            continue;
        }
        let message = message_of(in_chat.chat, sent)?;
        let at = KeptAt::NotSent { after, counter: message.counter };
        kept::keep(locked, in_chat.files, in_chat.chat, at, &[Kept::NotSent { after, message }])?;
    }
    Ok(())
}

/// Each of `gone`, never sent, as it is kept with the item `after` that
/// put it out of reach; but those kept as their chat was given up, which
/// those entries now say.
pub(crate) fn never_sent(
    locked: &Locked,
    in_chat: InChat<'_>,
    after: u64,
    gone: &[Unordered],
) -> Result<Vec<Kept>, Failure> {
    let mut kept = KeptNumbers::of(in_chat.files, in_chat.chat);
    let mut never = Vec::new();
    for sent in gone {
        if !settle_with(locked, in_chat, sent, Became::NeverSent, &mut kept)? {
            never.push(Kept::NotSent { after, message: message_of(in_chat.chat, sent)? });
        }
    }
    Ok(never)
}

/// Whether the client `here` settles what the client `by` set aside: its
/// own, or one of a client that ended.
pub(crate) fn settles(locked: &Locked, here: ClientId, by: ClientId) -> Result<bool, Failure> {
    Ok(by == here || !clients::is_running(locked, by)?)
}

fn message_of(chat: &[u8], sent: &Unordered) -> Result<KeptMessage, Failure> {
    let message = sent.sealed_message(chat)?;
    Ok(KeptMessage::of(&message))
}
