//! A message a chat never opened set aside, as bytes: the body is this
//! release's `ChatStillborn` message, turned into the client's own
//! [`StillbornMessage`] where it is read and checked there.

use super::StillbornMessage;
use crate::file_body::{fixed, required};
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::session_chat::folder::kept_chat::kept::KeptMessage;
use crate::wire::yori::files::m1 as wire;

/// A message of a chat never opened.
pub(super) static CHAT_STILLBORN: ChatFile<StillbornMessage, wire::ChatStillborn> = ChatFile::new(
    (ChatFileKind::Stillborn, b"yoristbn", "a message of a chat never opened"),
    crate::legacy::to_wire::stillborn,
    from_wire,
    to_wire,
);

/// The kind as it lies on disk: each in a session's stillborn folder, but for one set aside.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[
        yori_proto::keeping::Step::Steps(crate::session_chat::folder::sessions::session_files::SESSION_FOLDERS),
        yori_proto::keeping::Step::Named(super::STILLBORN),
        yori_proto::keeping::Step::Each(|name| {
            super::sequence_of(name).is_some() && !name.contains(yori_net::fs::SET_ASIDE)
        }),
    ];
    CHAT_STILLBORN.file_kind(AT)
}

fn from_wire(kept: wire::ChatStillborn) -> Result<StillbornMessage, String> {
    let message = required(kept.message, "message")?;
    let message = KeptMessage {
        sender: fixed(message.sender, "message.sender")?,
        sent_at: message.sent_at,
        counter: message.counter,
        text: message.text,
        terminal: message.terminal,
        signed: message.signed,
    };
    Ok(StillbornMessage { chat: kept.chat, nth: kept.nth, message })
}

fn to_wire(kept: &StillbornMessage) -> wire::ChatStillborn {
    let message = &kept.message;
    let message = wire::chat_stillborn::Message {
        sender: message.sender.to_vec(),
        sent_at: message.sent_at,
        counter: message.counter,
        text: message.text.clone(),
        terminal: message.terminal.clone(),
        signed: message.signed.clone(),
    };
    wire::ChatStillborn { required: Vec::new(), chat: kept.chat.clone(), nth: kept.nth, message: Some(message) }
}
