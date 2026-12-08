//! A session's chat's id: 32 bytes, the session's `next` (16 random
//! bytes its machine chooses in memory while the session has no chat,
//! never kept, and a new one after every end), then 16 random bytes the
//! opening device draws itself. The machine checks only that a chat it
//! opens begins with `next`: it can name any `next`, but never the half
//! an honest device draws, so no machine can make one open a chat under
//! an id used before.

/// The bytes of a session's `next`, the first half of the id of the chat
/// it opens next.
pub const NEXT_LEN: usize = 16;

/// The bytes of a session's chat's id.
pub const CHAT_ID_LEN: usize = 32;

/// The first half of a session's next chat's id, as its machine chose it.
pub type Next = [u8; NEXT_LEN];

/// Whether `id` is the id of a chat that may be opened when the session's
/// `next` is `next`: 32 bytes, beginning with it.
pub fn opens_next(id: &[u8], next: &Next) -> bool {
    id.len() == CHAT_ID_LEN && id.starts_with(next)
}

/// The id of a chat a device opens: `next`, then `own`, the 16 random
/// bytes it drew.
pub fn chat_id(next: &Next, own: &[u8; CHAT_ID_LEN - NEXT_LEN]) -> [u8; CHAT_ID_LEN] {
    let mut id = [0; CHAT_ID_LEN];
    id[..NEXT_LEN].copy_from_slice(next);
    id[NEXT_LEN..].copy_from_slice(own);
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_opens_next_only_whole_and_beginning_with_it() {
        let next = [5; NEXT_LEN];
        let id = chat_id(&next, &[9; 16]);
        assert_eq!((&id[..16], &id[16..]), (&next[..], &[9; 16][..]));
        assert!(opens_next(&id, &next));
        assert!(!opens_next(&id, &[6; NEXT_LEN]), "another next");
        assert!(!opens_next(&id[..31], &next), "short");
        assert!(!opens_next(&[&id[..], &[0]].concat(), &next), "long");
    }
}
