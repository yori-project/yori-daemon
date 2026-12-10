//! A session's history (sessions.md, The session history), read as an
//! Owner of its machine reads it. Protocol people only.

use super::{Person, Terminal};
use crate::client::{Client, Reply};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, HistoryEntry, MAX_HISTORY_PAGE, ServerMsg};

// Steps.
impl Person {
    /// They read the history of `t`'s session (`SessionHistory`, as an
    /// Owner of its machine): its newest entries, a page of them, oldest
    /// first.
    pub async fn reads_the_session_history_of(&self, t: &Terminal) -> Result<Vec<HistoryEntry>> {
        self.step(format!("reads the history of {}", t.session), async {
            let c = self.protocol()?;
            session_history(&c, self, &t.session).await
        })
        .await
    }
}

/// The newest page of `session`'s history, as `person` on `c` is answered
/// it.
pub(super) async fn session_history(c: &Client, person: &Person, session: &str) -> Result<Vec<HistoryEntry>> {
    let read =
        |id| ClientMsg::SessionHistory { id, session: session.to_string(), before: None, limit: MAX_HISTORY_PAGE };
    match c.request(read, CHECK_TIMEOUT).await? {
        Some(Reply::Answer(answer)) => match *answer {
            ServerMsg::SessionHistory { entries, .. } => Ok(entries),
            other => bail!("{person}'s read of {session}'s history was answered {other:?}"),
        },
        Some(other) => bail!("{person}'s read of {session}'s history was answered {other:?}"),
        None => bail!("{person}'s read of {session}'s history wasn't answered"),
    }
}
