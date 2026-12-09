//! Legacy's agents' conversations as Yori's own.

use crate::legacy::conversation::Conversation;

impl From<Conversation> for crate::Conversation {
    fn from(conversation: Conversation) -> crate::Conversation {
        crate::Conversation { program: conversation.program, id: conversation.id }
    }
}
