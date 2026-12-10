//! Legacy's readers: each kind of chat file's format-1 body, decoded as
//! 0.1.1 encodes it, as this release's message of that kind, which the
//! kind then checks and turns into its own value as it does any file's.
//! Read only, and deleted with legacy.

use super::cannot_follow::{CannotFollow, CannotFollowMark};
use super::chat_state::{Adding, ChatState, Fetched, JoinedBy, Posting, Unordered, WaitingChange};
use super::chats_record::{CameIn, ChatEntry, ChatsRecord, How};
use super::kept::{Kept, KeptHole, KeptMessage, KeptRemover};
use super::known::Known;
use super::let_in::{LetIn, Sessions};
use super::stillborn::StillbornMessage;
use crate::wire::yori::files::m1 as wire;
use serde::de::DeserializeOwned;
use wire::chat_chats::entry::came_in;
use wire::chat_kept::kept::Kept as KeptCase;
use wire::chat_kept::remover::By;
use wire::chat_let_in::machine::Device;
use wire::chat_state::unordered::posting;

/// A format-1 chat state's body as this release's.
pub(crate) fn chat_state(body: &[u8]) -> Result<wire::ChatState, String> {
    let state: ChatState = decode(body)?;
    Ok(wire::ChatState {
        required: Vec::new(),
        group: state.group,
        taken: state.taken,
        joined: state.joined.map(|JoinedBy { order, added_by, gathering }| wire::chat_state::JoinedBy {
            order,
            added_by: added_by.to_vec(),
            gathering,
        }),
        opened: state.opened,
        unordered: state.unordered.into_iter().map(unordered).collect(),
        change: state.change.map(|WaitingChange { epoch, commit, welcome }| wire::chat_state::WaitingChange {
            epoch,
            commit,
            welcome,
        }),
        adding: state.adding.map(adding),
        asked: state.asked,
        fetched: state.fetched.into_iter().map(fetched).collect(),
        removing: state.removing.map(|device| device.to_vec()),
    })
}

fn unordered(Unordered { ciphertext, message, epoch, by, posting }: Unordered) -> wire::chat_state::Unordered {
    let posting = match posting {
        Posting::AsSealed => posting::Posting::AsSealed(posting::AsSealed {}),
        Posting::SealAgain { relay_epoch } => posting::Posting::SealAgain(posting::SealAgain { relay_epoch }),
    };
    wire::chat_state::Unordered {
        ciphertext,
        message,
        epoch,
        by: by.0.to_vec(),
        posting: Some(wire::chat_state::unordered::Posting { posting: Some(posting) }),
    }
}

fn adding(Adding { device, key_package, passing, added_at }: Adding) -> wire::chat_state::Adding {
    let passing = passing.map(|pieces| wire::chat_state::adding::Passing { pieces });
    wire::chat_state::Adding { device: device.to_vec(), key_package, passing, added_at }
}

fn fetched(Fetched { device, key_package }: Fetched) -> wire::chat_state::Fetched {
    wire::chat_state::Fetched { device: device.to_vec(), key_package }
}

/// A format-1 list of the devices let in as this release's: by machine,
/// then by device, each in the order first let in.
pub(crate) fn let_in(body: &[u8]) -> Result<wire::ChatLetIn, String> {
    let mut machines: Vec<wire::chat_let_in::Machine> = Vec::new();
    for LetIn { machine, sessions, device } in decode::<Vec<LetIn>>(body)? {
        let at = match machines.iter().position(|kept| kept.machine == machine) {
            Some(at) => at,
            None => {
                machines.push(wire::chat_let_in::Machine { machine: machine.to_vec(), devices: Vec::new() });
                machines.len() - 1
            }
        };
        let devices = &mut machines[at].devices;
        let at = match devices.iter().position(|kept| kept.device == device) {
            Some(at) => at,
            None => {
                devices.push(Device { device: device.to_vec(), every: None, sessions: Vec::new() });
                devices.len() - 1
            }
        };
        match sessions {
            Sessions::One(session) => devices[at].sessions.push(session),
            Sessions::Every { except } => {
                devices[at].every = Some(wire::chat_let_in::machine::device::Every { except })
            }
        }
    }
    Ok(wire::ChatLetIn { required: Vec::new(), machines })
}

/// A format-1 record of a session's chats as this release's.
pub(crate) fn chats_record(body: &[u8]) -> Result<wire::ChatChats, String> {
    let ChatsRecord { entries, chats_let_go } = decode(body)?;
    Ok(wire::ChatChats { required: Vec::new(), entries: entries.into_iter().map(chat_entry).collect(), chats_let_go })
}

fn chat_entry(ChatEntry { id, epoch, came_in, rejoins_let_go }: ChatEntry) -> wire::chat_chats::Entry {
    let came_in = came_in.into_iter().map(|CameIn { sequence, how }| {
        let how = match how {
            How::Opened => came_in::how::How::Opened(came_in::how::Opened {}),
            How::Joined { by, machine_itself, accepted, order } => {
                came_in::how::How::Joined(came_in::how::Joined { by: by.to_vec(), machine_itself, accepted, order })
            }
        };
        wire::chat_chats::entry::CameIn { sequence, how: Some(came_in::How { how: Some(how) }) }
    });
    wire::chat_chats::Entry { id, epoch, came_in: came_in.collect(), rejoins_let_go }
}

/// A format-1 list of a session's known devices as this release's, those
/// accepted grouped by the chat they were accepted for.
pub(crate) fn known(body: &[u8]) -> Result<wire::ChatKnown, String> {
    let Known { chat, devices, accepted } = decode(body)?;
    let mut grouped: Vec<wire::chat_known::Accepted> = Vec::new();
    for accepted in accepted {
        match grouped.iter_mut().find(|group| group.chat == accepted.chat) {
            Some(group) => group.devices.push(accepted.device.to_vec()),
            None => grouped
                .push(wire::chat_known::Accepted { chat: accepted.chat, devices: vec![accepted.device.to_vec()] }),
        }
    }
    let devices = devices.iter().map(|device| device.to_vec()).collect();
    Ok(wire::ChatKnown { required: Vec::new(), chat, devices, accepted: grouped })
}

/// A format-1 mark that a home can't follow a chat as this release's.
pub(crate) fn cannot_follow(body: &[u8]) -> Result<wire::ChatCannotFollow, String> {
    let CannotFollowMark { chat, epoch, why, at } = decode(body)?;
    let why = match why {
        CannotFollow::Commit => wire::chat_cannot_follow::Why::Commit,
        CannotFollow::Missed => wire::chat_cannot_follow::Why::Missed,
        CannotFollow::NoState => wire::chat_cannot_follow::Why::NoState,
        CannotFollow::Welcome => wire::chat_cannot_follow::Why::Welcome,
    };
    Ok(wire::ChatCannotFollow { required: Vec::new(), chat, epoch, why: why.into(), at })
}

/// A format-1 file of a kept chat as this release's.
pub(crate) fn kept(body: &[u8]) -> Result<wire::ChatKept, String> {
    let items = decode::<Vec<Kept>>(body)?.into_iter().zip(0..).map(|(kept, place)| wire::chat_kept::Item {
        place,
        kept: Some(wire::chat_kept::Kept { kept: Some(kept_case(kept)) }),
    });
    Ok(wire::ChatKept { required: Vec::new(), items: items.collect() })
}

fn kept_case(kept: Kept) -> KeptCase {
    let unsent = |after, message| wire::chat_kept::Unsent { after, message: Some(kept_message(message)) };
    match kept {
        Kept::Message { order, at, message } => {
            KeptCase::Said(wire::chat_kept::Said { order, at, message: Some(kept_message(message)) })
        }
        Kept::Joined { order, at, device, added_by } => KeptCase::Joined(wire::chat_kept::Joined {
            order,
            at,
            device: device.to_vec(),
            added_by: added_by.to_vec(),
        }),
        Kept::Left { order, at, device, by } => KeptCase::Left(wire::chat_kept::Left {
            order,
            at,
            device: device.to_vec(),
            by: Some(wire::chat_kept::Remover { by: Some(remover(by)) }),
        }),
        Kept::History { added_by, messages, holes } => KeptCase::History(history(added_by, messages, holes)),
        Kept::NotSent { after, message } => KeptCase::NotSent(unsent(after, message)),
        Kept::MaybeNotSent { after, message } => KeptCase::MaybeNotSent(unsent(after, message)),
    }
}

fn remover(by: KeptRemover) -> By {
    match by {
        KeptRemover::Machine => By::Machine(wire::chat_kept::Plain {}),
        KeptRemover::Device(device) => By::Device(device.to_vec()),
        KeptRemover::Newcomer => By::Newcomer(wire::chat_kept::Plain {}),
    }
}

fn history(added_by: [u8; 32], messages: Vec<KeptMessage>, holes: Vec<KeptHole>) -> wire::chat_kept::History {
    let messages = messages
        .into_iter()
        .zip(0..)
        .map(|(message, place)| wire::chat_kept::history::Passed { place, message: Some(kept_message(message)) });
    let holes = holes.into_iter().zip(0..).map(|(KeptHole { sender, after, missing }, place)| {
        wire::chat_kept::history::Hole { place, sender: sender.to_vec(), after, missing }
    });
    wire::chat_kept::History { added_by: added_by.to_vec(), messages: messages.collect(), holes: holes.collect() }
}

fn kept_message(
    KeptMessage { sender, sent_at, counter, text, terminal, signed }: KeptMessage,
) -> wire::chat_kept::Message {
    wire::chat_kept::Message { sender: sender.to_vec(), sent_at, counter, text, terminal, signed }
}

/// A format-1 message of a chat never opened as this release's.
pub(crate) fn stillborn(body: &[u8]) -> Result<wire::ChatStillborn, String> {
    let StillbornMessage { chat, nth, message } = decode(body)?;
    let KeptMessage { sender, sent_at, counter, text, terminal, signed } = message;
    let message = wire::chat_stillborn::Message { sender: sender.to_vec(), sent_at, counter, text, terminal, signed };
    Ok(wire::ChatStillborn { required: Vec::new(), chat, nth, message: Some(message) })
}

fn decode<L: DeserializeOwned>(body: &[u8]) -> Result<L, String> {
    postcard::from_bytes(body).map_err(|e| format!("it doesn't decode: {e}"))
}
