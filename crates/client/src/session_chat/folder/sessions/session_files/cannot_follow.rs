//! The mark that this home can't follow a chat as bytes: the body is this
//! release's `ChatCannotFollow` message, turned into the client's own
//! [`CannotFollowMark`] where it is read and checked there.

use super::CannotFollowMark;
use crate::chat::CannotFollow;
use crate::session_chat::events::ChatFileKind;
use crate::session_chat::folder::chat_file::ChatFile;
use crate::wire::yori::files::m1 as wire;
use wire::chat_cannot_follow::Why;

/// What this home can't follow.
pub(super) static CHAT_CANNOT_FOLLOW: ChatFile<CannotFollowMark, wire::ChatCannotFollow> = ChatFile::new(
    (ChatFileKind::CannotFollow, b"yoricant", "what this home can't follow"),
    crate::legacy::to_wire::cannot_follow,
    from_wire,
    to_wire,
);

/// The kind as it lies on disk: one in each session's folder.
pub(in crate::session_chat::folder) fn file_kind() -> yori_proto::keeping::FileKind {
    const AT: &[yori_proto::keeping::Step] = &[
        yori_proto::keeping::Step::Steps(crate::session_chat::folder::sessions::session_files::SESSION_FOLDERS),
        yori_proto::keeping::Step::Named(super::CANNOT_FOLLOW),
    ];
    CHAT_CANNOT_FOLLOW.file_kind(AT)
}

/// A reason this release doesn't know needs a feature the file would
/// require, so one here is damage.
fn from_wire(mark: wire::ChatCannotFollow) -> Result<CannotFollowMark, String> {
    let why = match Why::try_from(mark.why) {
        Ok(Why::Commit) => CannotFollow::Commit,
        Ok(Why::Missed) => CannotFollow::Missed,
        Ok(Why::NoState) => CannotFollow::NoState,
        Ok(Why::Welcome) => CannotFollow::Welcome,
        Ok(Why::Unspecified) | Err(_) => return Err(format!("it gives no reason it can't follow ({})", mark.why)),
    };
    Ok(CannotFollowMark { chat: mark.chat, epoch: mark.epoch, why, at: mark.at })
}

fn to_wire(mark: &CannotFollowMark) -> wire::ChatCannotFollow {
    let why = match mark.why {
        CannotFollow::Commit => Why::Commit,
        CannotFollow::Missed => Why::Missed,
        CannotFollow::NoState => Why::NoState,
        CannotFollow::Welcome => Why::Welcome,
    };
    wire::ChatCannotFollow {
        required: Vec::new(),
        chat: mark.chat.clone(),
        epoch: mark.epoch,
        why: why.into(),
        at: mark.at,
    }
}
