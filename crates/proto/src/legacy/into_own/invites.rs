//! How legacy's invites ended, as Yori's own.

use crate::legacy::InviteEnd;

impl From<InviteEnd> for crate::InviteEnd {
    fn from(how: InviteEnd) -> crate::InviteEnd {
        match how {
            InviteEnd::Used { by } => crate::InviteEnd::Used { by },
            InviteEnd::Expired => crate::InviteEnd::Expired,
            InviteEnd::Revoked => crate::InviteEnd::Revoked,
            InviteEnd::Failed => crate::InviteEnd::Failed,
            InviteEnd::SessionEnded => crate::InviteEnd::SessionEnded,
        }
    }
}
