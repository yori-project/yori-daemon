//! The entries of the messages a home gave up with a chat's state, in the kept
//! chat ([`crate::session_chat::folder::kept_chat::kept`]), each under its
//! [`MessageId`]:
//!
//! - `g<id>`, written as the chat's state goes: maybe not sent, or not
//!   sent for sure. Once what became of it is kept, it is written again
//!   empty, so that a lookup by its name alone finds it settled; it is
//!   never deleted.
//! - What it became, at its place: `<order>a<id>`, the message where the
//!   chat relay ordered it, or not sent after the item it was given up
//!   after; or, the chat history passed on showing it sent, in that
//!   history's own file. Written whole before its `g` is emptied.
//!
//! A client that dies between the two leaves the `g` saying maybe beside
//! what it became. One rule makes that whole: a `g` saying maybe whose
//! message (by sender and counter) is kept elsewhere is settled, so no
//! reader is told it ([`told`]), and the first client to settle it
//! empties it ([`GivenUpKept::KeptElsewhere`]).

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_folder::{Locked, hex};
use crate::session_chat::folder::kept_chat::kept::{
    ANSWERED, GIVEN_UP, Kept, KeptMessage, KeptNumbers, Number, decoded, write,
};
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use std::collections::HashSet;
use std::path::PathBuf;
use yori_chat::MessageId;

/// What a message given up with its chat's state is kept as now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GivenUpKept {
    /// Maybe not sent, after the item of order `after`: what became of
    /// it may still be learnt.
    Unsure { after: u64, message: KeptMessage },
    /// Maybe not sent by its entry, but its message is kept elsewhere
    /// already (a client died after keeping what it became and before
    /// emptying its entry): settled, its entry to be emptied by whoever
    /// settles it ([`settled_elsewhere`]).
    KeptElsewhere,
    /// Settled: not sent for sure, or what became of it is kept.
    Settled,
}

/// What became of a message given up, to keep at its place.
pub(crate) struct Answer {
    /// The order it is kept at: where the relay ordered it, or the item
    /// it is shown after.
    pub(crate) at: u64,
    pub(crate) kept: Kept,
}

/// The chat `chat`, and the files of the session whose chat it is.
#[derive(Clone, Copy)]
pub(crate) struct InChat<'a> {
    pub(crate) files: &'a SessionFiles,
    pub(crate) chat: &'a [u8],
}

impl InChat<'_> {
    fn path(self, name: String) -> PathBuf {
        self.files.kept().join(hex(self.chat)).join(name)
    }
}

/// Keeps `kept` (maybe not sent, or not sent for sure) as the entry of
/// the message `id`, given up with its chat's state.
pub(crate) fn keep_given_up(locked: &Locked, of: InChat<'_>, id: &MessageId, kept: Kept) -> Result<(), Failure> {
    write(locked, &of.path(given_up_name(&hex(id.as_bytes()))), &[kept])
}

/// What the message `id` given up with its chat's state is kept as, if
/// it was given up, `kept` being what the chat keeps elsewhere.
pub(crate) fn given_up(
    locked: &Locked,
    of: InChat<'_>,
    id: &MessageId,
    kept: &mut KeptNumbers<'_>,
) -> Result<Option<GivenUpKept>, Failure> {
    given_up_named(locked, of, &hex(id.as_bytes()), kept)
}

fn given_up_named(
    locked: &Locked,
    of: InChat<'_>,
    id: &str,
    kept: &mut KeptNumbers<'_>,
) -> Result<Option<GivenUpKept>, Failure> {
    Ok(Some(match entry(locked, of, id)? {
        None => return Ok(None),
        Some(None) => GivenUpKept::Settled,
        Some(Some((_, message))) if kept.hold(locked, &message)? => GivenUpKept::KeptElsewhere,
        Some(Some((after, message))) => GivenUpKept::Unsure { after, message },
    }))
}

/// The entry of the message `id` given up, if it was: what it says is
/// maybe not sent, after which item, if it says so.
fn entry(locked: &Locked, of: InChat<'_>, id: &str) -> Result<Option<Option<(u64, KeptMessage)>>, Failure> {
    let path = of.path(given_up_name(id));
    let Some(bytes) = locked.read(&path)? else { return Ok(None) };
    Ok(Some(decoded(&path, &bytes)?.into_iter().find_map(|kept| match kept {
        Kept::MaybeNotSent { after, message } => Some((after, message)),
        _ => None,
    })))
}

/// What a reader is told of `entry`, a given-up message's entry, `kept`
/// being what the chat keeps elsewhere: nothing of a message kept there,
/// which is told there.
pub(crate) fn told(locked: &Locked, entry: Vec<Kept>, kept: &mut KeptNumbers<'_>) -> Result<Vec<Kept>, Failure> {
    let mut told = Vec::new();
    for entry in entry {
        if let Kept::MaybeNotSent { message, .. } = &entry
            && kept.hold(locked, message)?
        {
            continue;
        }
        told.push(entry);
    }
    Ok(told)
}

/// The message `id`, found kept elsewhere ([`GivenUpKept::KeptElsewhere`]),
/// is settled: its entry is emptied.
pub(crate) fn settled_elsewhere(locked: &Locked, of: InChat<'_>, id: &MessageId) -> Result<(), Failure> {
    settled(locked, of, &hex(id.as_bytes()))
}

/// The message `id`, given up and kept as maybe not sent, is known now to
/// have become what `became` says: kept as that at its place, under a
/// name of its own that every reader reads, then its entry emptied.
pub(crate) fn answer(locked: &Locked, of: InChat<'_>, id: &MessageId, became: Answer) -> Result<(), Failure> {
    let id = hex(id.as_bytes());
    write(locked, &of.path(format!("{:020}{ANSWERED}{id}", became.at)), &[became.kept])?;
    settled(locked, of, &id)
}

fn settled(locked: &Locked, of: InChat<'_>, id: &str) -> Result<(), Failure> {
    write(locked, &of.path(given_up_name(id)), &[])
}

/// The entries of the messages among `messages` (by sender and counter,
/// the sender perhaps this home's device key before a new one) that this
/// home gave up as maybe not sent: once `messages` are kept, they were
/// sent ([`passed_on`]). `messages` are kept nowhere else yet, so none of
/// those entries is settled by a message kept elsewhere.
pub(crate) fn unsure_among(locked: &Locked, of: InChat<'_>, messages: &[KeptMessage]) -> Result<Vec<String>, Failure> {
    let among: HashSet<Number> = messages.iter().map(KeptMessage::number).collect();
    let mut unsure = Vec::new();
    for name in locked.names(&of.files.kept().join(hex(of.chat)))? {
        let Some(id) = name.strip_prefix(GIVEN_UP) else { continue };
        if let Some(Some((_, message))) = entry(locked, of, id)?
            && among.contains(&message.number())
        {
            unsure.push(id.to_string());
        }
    }
    Ok(unsure)
}

/// The messages whose entries are `unsure` ([`unsure_among`]) are kept
/// now in the chat history passed on: their entries are emptied.
pub(crate) fn passed_on(locked: &Locked, of: InChat<'_>, unsure: &[String]) -> Result<(), Failure> {
    unsure.iter().try_for_each(|id| settled(locked, of, id))
}

fn given_up_name(id: &str) -> String {
    format!("{GIVEN_UP}{id}")
}
