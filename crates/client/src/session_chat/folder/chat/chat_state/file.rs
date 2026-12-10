//! A chat's state file as bytes: its body is this release's `ChatState`
//! message, turned into the client's own [`ChatState`] where it is read and
//! checked there.

use super::{Adding, ChatState, Fetched, JoinedBy, Posting, Unordered, WaitingChange};
use crate::file_body::{fixed, required};
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::session_chat::folder::clients::ClientId;
use crate::wire::yori::files::m1 as wire;
use wire::chat_state::unordered::posting;

/// A chat's state file.
pub(super) static CHAT_STATE: ChatFile<ChatState, wire::ChatState> = ChatFile::new(
    (ChatFileKind::State, b"yorihome", "a chat's state"),
    crate::legacy::to_wire::chat_state,
    from_wire,
    to_wire,
);

/// The kind as it lies on disk: one in each chat's folder.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[
        yori_proto::keeping::Step::Named(super::CHATS),
        yori_proto::keeping::Step::Each(crate::session_chat::folder::chat_folder::is_hex),
        yori_proto::keeping::Step::Named(super::STATE_FILE),
    ];
    CHAT_STATE.file_kind(AT)
}

fn from_wire(state: wire::ChatState) -> Result<ChatState, String> {
    let joined = state.joined.map(|joined| -> Result<JoinedBy, String> {
        Ok(JoinedBy {
            order: joined.order,
            added_by: fixed(joined.added_by, "joined.added_by")?,
            gathering: joined.gathering,
        })
    });
    let change = state.change.map(|change| WaitingChange {
        epoch: change.epoch,
        commit: change.commit,
        welcome: change.welcome,
    });
    Ok(ChatState {
        group: state.group,
        taken: state.taken,
        joined: joined.transpose()?,
        opened: state.opened,
        unordered: state.unordered.into_iter().map(unordered).collect::<Result<_, _>>()?,
        change,
        adding: state.adding.map(adding).transpose()?,
        asked: state.asked,
        fetched: state.fetched.into_iter().map(fetched).collect::<Result<_, _>>()?,
        removing: state.removing.map(|device| fixed(device, "removing")).transpose()?,
    })
}

fn unordered(sent: wire::chat_state::Unordered) -> Result<Unordered, String> {
    let posting = required(sent.posting.and_then(|posting| posting.posting), "unordered.posting")?;
    Ok(Unordered {
        ciphertext: sent.ciphertext,
        message: sent.message,
        epoch: sent.epoch,
        by: ClientId::from_bytes(fixed(sent.by, "unordered.by")?),
        posting: match posting {
            posting::Posting::AsSealed(posting::AsSealed {}) => Posting::AsSealed,
            posting::Posting::SealAgain(posting::SealAgain { relay_epoch }) => Posting::SealAgain { relay_epoch },
        },
    })
}

fn adding(adding: wire::chat_state::Adding) -> Result<Adding, String> {
    Ok(Adding {
        device: fixed(adding.device, "adding.device")?,
        key_package: adding.key_package,
        passing: adding.passing.map(|passing| passing.pieces),
        added_at: adding.added_at,
    })
}

fn fetched(fetched: wire::chat_state::Fetched) -> Result<Fetched, String> {
    Ok(Fetched { device: fixed(fetched.device, "fetched.device")?, key_package: fetched.key_package })
}

fn to_wire(state: &ChatState) -> wire::ChatState {
    let joined = state.joined.as_ref().map(|joined| wire::chat_state::JoinedBy {
        order: joined.order,
        added_by: joined.added_by.to_vec(),
        gathering: joined.gathering,
    });
    let change = state.change.as_ref().map(|change| wire::chat_state::WaitingChange {
        epoch: change.epoch,
        commit: change.commit.clone(),
        welcome: change.welcome.clone(),
    });
    let adding = state.adding.as_ref().map(|adding| wire::chat_state::Adding {
        device: adding.device.to_vec(),
        key_package: adding.key_package.clone(),
        passing: adding.passing.clone().map(|pieces| wire::chat_state::adding::Passing { pieces }),
        added_at: adding.added_at,
    });
    let fetched = state.fetched.iter().map(|fetched| wire::chat_state::Fetched {
        device: fetched.device.to_vec(),
        key_package: fetched.key_package.clone(),
    });
    wire::ChatState {
        required: Vec::new(),
        group: state.group.clone(),
        taken: state.taken,
        joined,
        opened: state.opened,
        unordered: state.unordered.iter().map(unordered_to_wire).collect(),
        change,
        adding,
        asked: state.asked,
        fetched: fetched.collect(),
        removing: state.removing.map(|device| device.to_vec()),
    }
}

fn unordered_to_wire(sent: &Unordered) -> wire::chat_state::Unordered {
    let posting = match sent.posting {
        Posting::AsSealed => posting::Posting::AsSealed(posting::AsSealed {}),
        Posting::SealAgain { relay_epoch } => posting::Posting::SealAgain(posting::SealAgain { relay_epoch }),
    };
    wire::chat_state::Unordered {
        ciphertext: sent.ciphertext.clone(),
        message: sent.message.clone(),
        epoch: sent.epoch,
        by: sent.by.bytes().to_vec(),
        posting: Some(wire::chat_state::unordered::Posting { posting: Some(posting) }),
    }
}
