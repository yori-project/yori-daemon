//! A file of a kept chat as bytes: the body is this release's `ChatKept`
//! message, turned into the client's own things [`Kept`] where it is read
//! and checked there. It is written once, so each list's items are keyed by
//! their place in it.

use super::{Kept, KeptHole, KeptMessage, KeptRemover};
use crate::file_body::{fixed, required};
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::wire::yori::files::m1 as wire;
use wire::chat_kept::kept::Kept as Case;
use wire::chat_kept::remover::By;

/// A file of a kept chat.
pub(super) static CHAT_KEPT: ChatFile<Vec<Kept>, wire::ChatKept> = ChatFile::new(
    (ChatFileKind::Kept, b"yorikept", "a kept chat's file"),
    crate::legacy::to_wire::kept,
    from_wire,
    |kept| to_wire(kept),
);

/// The kind as it lies on disk: each in a kept chat's folder of a session, but for one set aside.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[
        yori_proto::keeping::Step::Steps(crate::session_chat::folder::sessions::session_files::SESSION_FOLDERS),
        yori_proto::keeping::Step::Named(crate::session_chat::folder::sessions::session_files::KEPT),
        yori_proto::keeping::Step::Each(crate::session_chat::folder::chat_folder::is_hex),
        yori_proto::keeping::Step::Each(|name| !name.contains(yori_net::fs::SET_ASIDE)),
    ];
    CHAT_KEPT.file_kind(AT)
}

fn from_wire(file: wire::ChatKept) -> Result<Vec<Kept>, String> {
    let item = |item: wire::chat_kept::Item| kept(required(item.kept.and_then(|kept| kept.kept), "items.kept")?);
    file.items.into_iter().map(item).collect()
}

fn kept(case: Case) -> Result<Kept, String> {
    Ok(match case {
        Case::Said(said) => Kept::Message { order: said.order, at: said.at, message: message(said.message)? },
        Case::Joined(joined) => Kept::Joined {
            order: joined.order,
            at: joined.at,
            device: fixed(joined.device, "joined.device")?,
            added_by: fixed(joined.added_by, "joined.added_by")?,
        },
        Case::Left(left) => Kept::Left {
            order: left.order,
            at: left.at,
            device: fixed(left.device, "left.device")?,
            by: remover(required(left.by.and_then(|by| by.by), "left.by")?)?,
        },
        Case::History(history) => Kept::History {
            added_by: fixed(history.added_by, "history.added_by")?,
            messages: history.messages.into_iter().map(|passed| message(passed.message)).collect::<Result<_, _>>()?,
            holes: history.holes.into_iter().map(hole).collect::<Result<_, _>>()?,
        },
        Case::NotSent(unsent) => Kept::NotSent { after: unsent.after, message: message(unsent.message)? },
        Case::MaybeNotSent(unsent) => Kept::MaybeNotSent { after: unsent.after, message: message(unsent.message)? },
    })
}

fn remover(by: By) -> Result<KeptRemover, String> {
    Ok(match by {
        By::Machine(wire::chat_kept::Plain {}) => KeptRemover::Machine,
        By::Device(device) => KeptRemover::Device(fixed(device, "left.by.device")?),
        By::Newcomer(wire::chat_kept::Plain {}) => KeptRemover::Newcomer,
    })
}

fn hole(hole: wire::chat_kept::history::Hole) -> Result<KeptHole, String> {
    Ok(KeptHole { sender: fixed(hole.sender, "history.holes.sender")?, after: hole.after, missing: hole.missing })
}

fn message(message: Option<wire::chat_kept::Message>) -> Result<KeptMessage, String> {
    let message = required(message, "message")?;
    Ok(KeptMessage {
        sender: fixed(message.sender, "message.sender")?,
        sent_at: message.sent_at,
        counter: message.counter,
        text: message.text,
        terminal: message.terminal,
        signed: message.signed,
    })
}

fn to_wire(kept: &[Kept]) -> wire::ChatKept {
    let item = |(kept, place): (&Kept, u64)| wire::chat_kept::Item {
        place,
        kept: Some(wire::chat_kept::Kept { kept: Some(case(kept)) }),
    };
    wire::ChatKept { required: Vec::new(), items: kept.iter().zip(0..).map(item).collect() }
}

fn case(kept: &Kept) -> Case {
    let unsent = |after, message| wire::chat_kept::Unsent { after, message: Some(message_to_wire(message)) };
    match kept {
        Kept::Message { order, at, message } => {
            Case::Said(wire::chat_kept::Said { order: *order, at: *at, message: Some(message_to_wire(message)) })
        }
        Kept::Joined { order, at, device, added_by } => Case::Joined(wire::chat_kept::Joined {
            order: *order,
            at: *at,
            device: device.to_vec(),
            added_by: added_by.to_vec(),
        }),
        Kept::Left { order, at, device, by } => Case::Left(wire::chat_kept::Left {
            order: *order,
            at: *at,
            device: device.to_vec(),
            by: Some(wire::chat_kept::Remover { by: Some(remover_to_wire(*by)) }),
        }),
        Kept::History { added_by, messages, holes } => Case::History(history_to_wire(added_by, messages, holes)),
        Kept::NotSent { after, message } => Case::NotSent(unsent(*after, message)),
        Kept::MaybeNotSent { after, message } => Case::MaybeNotSent(unsent(*after, message)),
    }
}

fn remover_to_wire(by: KeptRemover) -> By {
    match by {
        KeptRemover::Machine => By::Machine(wire::chat_kept::Plain {}),
        KeptRemover::Device(device) => By::Device(device.to_vec()),
        KeptRemover::Newcomer => By::Newcomer(wire::chat_kept::Plain {}),
    }
}

fn history_to_wire(added_by: &[u8; 32], messages: &[KeptMessage], holes: &[KeptHole]) -> wire::chat_kept::History {
    let passed = |(message, place)| wire::chat_kept::history::Passed { place, message: Some(message_to_wire(message)) };
    let hole = |(hole, place): (&KeptHole, u64)| wire::chat_kept::history::Hole {
        place,
        sender: hole.sender.to_vec(),
        after: hole.after,
        missing: hole.missing,
    };
    wire::chat_kept::History {
        added_by: added_by.to_vec(),
        messages: messages.iter().zip(0..).map(passed).collect(),
        holes: holes.iter().zip(0..).map(hole).collect(),
    }
}

fn message_to_wire(message: &KeptMessage) -> wire::chat_kept::Message {
    wire::chat_kept::Message {
        sender: message.sender.to_vec(),
        sent_at: message.sent_at,
        counter: message.counter,
        text: message.text.clone(),
        terminal: message.terminal.clone(),
        signed: message.signed.clone(),
    }
}
