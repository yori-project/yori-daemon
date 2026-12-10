//! A session's record of its chats as bytes: the body is this release's
//! `ChatChats` message, turned into the client's own [`ChatsRecord`] where
//! it is read and checked there.

use super::{CameIn, ChatEntry, ChatsRecord, How};
use crate::file_body::{fixed, required};
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::wire::yori::files::m1 as wire;
use prost::Name as _;
use wire::chat_chats::entry::came_in;
use yori_proto::keeping::{ItemKey, Kept};

/// A session's record of its chats.
pub(super) static CHAT_CHATS: ChatFile<ChatsRecord, wire::ChatChats> = ChatFile::new(
    (ChatFileKind::Chats, b"yorichts", "a session's chats"),
    crate::legacy::to_wire::chats_record,
    from_wire,
    to_wire,
);

/// The kind as it lies on disk: one in each session's folder.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[
        yori_proto::keeping::Step::Steps(crate::session_chat::folder::sessions::session_files::SESSION_FOLDERS),
        yori_proto::keeping::Step::Named(super::CHATS_FILE),
    ];
    CHAT_CHATS.file_kind(AT)
}

/// `record` with the numbers of the times this home came into each chat
/// that `kept` holds whole, which this release doesn't understand: why it
/// isn't a record when an entry is left with none at all.
pub(super) fn with_kept_rejoins(mut record: ChatsRecord, kept: &Kept<wire::ChatChats>) -> Result<ChatsRecord, String> {
    let came_in = format!("{}.came_in", wire::chat_chats::Entry::full_name());
    for item in kept.not_understood().into_iter().filter(|item| item.list == came_in) {
        let (ItemKey::Unsigned(sequence), [ItemKey::Bytes(id)]) = (&item.key, item.inside.as_slice()) else {
            return Err(format!("a time this home came into a chat, kept at {}, names no chat it has", item.key));
        };
        let entry = record.entries.iter_mut().find(|entry| entry.id == *id);
        entry.ok_or("a time this home came into a chat names no chat")?.kept_came_in.push(*sequence);
    }
    match record.entries.iter().any(|entry| entry.sequences().next().is_none()) {
        true => Err("a chat has no time this home came into it".to_string()),
        false => Ok(record),
    }
}

fn from_wire(record: wire::ChatChats) -> Result<ChatsRecord, String> {
    let entries = record.entries.into_iter().map(entry).collect::<Result<_, _>>()?;
    Ok(ChatsRecord { entries, chats_let_go: record.chats_let_go })
}

fn entry(entry: wire::chat_chats::Entry) -> Result<ChatEntry, String> {
    Ok(ChatEntry {
        id: entry.id,
        epoch: entry.epoch,
        came_in: entry.came_in.into_iter().map(came_in).collect::<Result<_, _>>()?,
        kept_came_in: Vec::new(),
        rejoins_let_go: entry.rejoins_let_go,
    })
}

fn came_in(came: wire::chat_chats::entry::CameIn) -> Result<CameIn, String> {
    let how = match required(came.how.and_then(|how| how.how), "entries.came_in.how")? {
        came_in::how::How::Opened(came_in::how::Opened {}) => How::Opened,
        came_in::how::How::Joined(joined) => How::Joined {
            by: fixed(joined.by, "entries.came_in.how.joined.by")?,
            machine_itself: joined.machine_itself,
            accepted: joined.accepted,
            order: joined.order,
        },
    };
    Ok(CameIn { sequence: came.sequence, how })
}

fn to_wire(record: &ChatsRecord) -> wire::ChatChats {
    let came_in = |came: &CameIn| {
        let how = match came.how {
            How::Opened => came_in::how::How::Opened(came_in::how::Opened {}),
            How::Joined { by, machine_itself, accepted, order } => {
                came_in::how::How::Joined(came_in::how::Joined { by: by.to_vec(), machine_itself, accepted, order })
            }
        };
        wire::chat_chats::entry::CameIn { sequence: came.sequence, how: Some(came_in::How { how: Some(how) }) }
    };
    let entry = |entry: &ChatEntry| wire::chat_chats::Entry {
        id: entry.id.clone(),
        epoch: entry.epoch,
        came_in: entry.came_in.iter().map(came_in).collect(),
        rejoins_let_go: entry.rejoins_let_go,
    };
    wire::ChatChats {
        required: Vec::new(),
        entries: record.entries.iter().map(entry).collect(),
        chats_let_go: record.chats_let_go,
    }
}
