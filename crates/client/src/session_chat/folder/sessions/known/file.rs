//! A session's known devices as bytes: the body is this release's
//! `ChatKnown` message, turned into the client's own [`Known`] where it is
//! read and checked there.

use super::{Accepted, Known};
use crate::file_body::fixed;
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::wire::yori::files::m1 as wire;

/// A session's known devices.
pub(super) static CHAT_KNOWN: ChatFile<Known, wire::ChatKnown> = ChatFile::new(
    (ChatFileKind::Known, b"yoriknow", "a session's known devices"),
    crate::legacy::to_wire::known,
    from_wire,
    to_wire,
);

/// The kind as it lies on disk: one in each session's folder.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[
        yori_proto::keeping::Step::Steps(crate::session_chat::folder::sessions::session_files::SESSION_FOLDERS),
        yori_proto::keeping::Step::Named(super::KNOWN_FILE),
    ];
    CHAT_KNOWN.file_kind(AT)
}

fn from_wire(known: wire::ChatKnown) -> Result<Known, String> {
    let accepted = |accepted: wire::chat_known::Accepted| -> Result<Accepted, String> {
        Ok(Accepted { chat: accepted.chat, devices: devices(accepted.devices, "accepted.devices")? })
    };
    Ok(Known {
        chat: known.chat,
        devices: devices(known.devices, "devices")?,
        accepted: known.accepted.into_iter().map(accepted).collect::<Result<_, _>>()?,
    })
}

fn devices(devices: Vec<Vec<u8>>, field: &str) -> Result<Vec<[u8; 32]>, String> {
    devices.into_iter().map(|device| fixed(device, field)).collect()
}

fn to_wire(known: &Known) -> wire::ChatKnown {
    let devices = |devices: &[[u8; 32]]| devices.iter().map(|device| device.to_vec()).collect();
    let accepted = known.accepted.iter().map(|accepted| wire::chat_known::Accepted {
        chat: accepted.chat.clone(),
        devices: devices(&accepted.devices),
    });
    wire::ChatKnown {
        required: Vec::new(),
        chat: known.chat.clone(),
        devices: devices(&known.devices),
        accepted: accepted.collect(),
    }
}
