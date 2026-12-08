//! `yori machines rm`: this home dials a machine no more, and deletes its
//! chats of that machine's sessions at once, asking first.

use crate::Conn;
use anyhow::{Result, bail};

/// What forgetting a machine does to this home's chats, said before it is
/// asked.
pub const CHATS_DELETED: &str = "this home's chats of its sessions are deleted at once";

/// `yori machines rm`: asked first, saying what goes with it, unless `yes`.
pub async fn remove(mut conn: Conn, who: String, yes: bool) -> Result<()> {
    if !yes && !crate::trust::confirmed(&removing(&who))? {
        bail!("nothing was changed");
    }
    crate::chat_folder::forget_machine(&mut conn, &who).await?;
    println!("this home no longer dials {who}");
    Ok(())
}

/// The question `yori machines rm` asks before it forgets `who`.
fn removing(who: &str) -> String {
    format!("This home stops dialing {who}, and {CHATS_DELETED}. Go on?")
}

#[cfg(test)]
mod tests {
    use super::removing;

    #[test]
    fn removing_a_machine_says_before_it_asks_that_its_chats_are_deleted_at_once() {
        assert_eq!(
            removing("studio"),
            "This home stops dialing studio, and this home's chats of its sessions are deleted at once. Go on?"
        );
    }
}
