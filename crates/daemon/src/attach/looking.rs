//! Rate-limited `Looking` reports and `SessionHistory` queries for [`Daemon`].

use crate::Daemon;
use crate::conn::Conn;
use crate::task_guard::TaskGuard;
use crate::terminal::Terminal;
use anyhow::Result;
use std::sync::Arc;
use yori_proto as proto;

impl Daemon {
    /// `conn` says whether it looks at `t`, attached on `channel`, now: taken
    /// at once while the connection is within [`proto::LOOKING_PER_SECOND`] a
    /// second, else kept (the latest for the channel) until there's room. Never
    /// answered, never refused.
    pub(super) fn looking(&self, conn: &Conn, channel: u16, t: &Arc<Terminal>, looking: bool) {
        let mut gate = conn.looking.lock().unwrap();
        let now = std::time::Instant::now();
        if gate.waiting.is_empty() && gate.room(now) {
            gate.taken.push_back(now);
            t.set_looking(conn.id, looking);
            return;
        }
        gate.waiting.insert(channel, (Arc::downgrade(t), looking));
        if gate.timing {
            return;
        }
        gate.timing = true;
        let (id, gates, channels) = (conn.id, Arc::downgrade(&conn.looking), Arc::downgrade(&conn.channels));
        gate.timer = Some(TaskGuard::spawn(async move {
            loop {
                let due = {
                    let Some(gates) = gates.upgrade() else { return };
                    let gate = gates.lock().unwrap();
                    gate.taken.front().map(|t| *t + proto::timers::get().looking_period)
                };
                if let Some(due) = due {
                    tokio::time::sleep_until(due.into()).await;
                }
                let (Some(gates), Some(channels)) = (gates.upgrade(), channels.upgrade()) else { return };
                let mut gate = gates.lock().unwrap();
                let now = std::time::Instant::now();
                while gate.room(now) {
                    let Some((channel, (terminal, looking))) = gate.waiting.pop_first() else { break };
                    gate.taken.push_back(now);
                    let attached = channels.lock().unwrap().get(&channel).and_then(|c| c.terminal().cloned());
                    if let (Some(now_there), Some(was)) = (attached, terminal.upgrade())
                        && Arc::ptr_eq(&now_there, &was)
                    {
                        was.set_looking(id, looking);
                    }
                }
                if gate.waiting.is_empty() {
                    gate.timing = false;
                    return;
                }
            }
        }));
    }

    /// `SessionHistory`: up to `limit` entries (at
    /// most [`proto::MAX_HISTORY_PAGE`]) of the history of the session
    /// `name` names (its name or `#id`, live, or the `#id` of one removed
    /// whose history is kept) before entry `before`, oldest first, and
    /// whether older ones are kept. Owners of the machine only: anyone else
    /// is refused as for a session they may not see, saying nothing of it.
    pub(crate) fn session_history(
        &self,
        conn: &Conn,
        name: &str,
        before: Option<u64>,
        limit: u32,
    ) -> Result<(Vec<proto::HistoryEntry>, bool)> {
        let unknown = || anyhow::anyhow!("no session called {name:?}");
        if !conn.grant.owns_machine() {
            return Err(unknown());
        }
        let live = self.sessions.lock().unwrap().find(name, |_| true).map(|s| s.id);
        let id = match live {
            Ok(id) => id,
            Err(e) => match proto::parse_id(name) {
                Some(id) if self.history.known(id).is_some_and(|(_, ended)| ended) => id,
                _ => return Err(e),
            },
        };
        let limit = usize::try_from(limit.min(proto::MAX_HISTORY_PAGE)).unwrap_or(0);
        let (mut entries, more) = self.history.page(id, before, limit).unwrap_or_default();
        if !conn.listed(yori_proto::capability::MIC) {
            entries.retain(|e| !matches!(e.what, proto::Happened::MicUsed { .. }));
        }
        Ok((entries, more))
    }
}
