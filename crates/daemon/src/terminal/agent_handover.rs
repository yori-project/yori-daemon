use super::Terminal;
#[cfg(test)]
mod tests;
use crate::conn::Conn;
use crate::request::agent_handover::cancellation::Flight;
use tokio::sync::oneshot;
use yori_proto::agent_handover::Refusal;
use yori_proto::holder::checked::{CheckedPaste, PasteResult};

impl Terminal {
    pub(crate) fn commit_handover_paste(
        &self,
        conn: &Conn,
        mut paste: CheckedPaste,
    ) -> Result<(Flight, oneshot::Receiver<PasteResult>), Refusal> {
        let state = self.state.lock().unwrap();
        if state.ended.is_some() || state.exiting || state.unreachable || state.approximate.is_some() {
            return Err(Refusal::TargetUnavailable);
        }
        if state.screen.encode_paste("") != b"\x1b[200~\x1b[201~" {
            return Err(Refusal::InputUnavailable);
        }
        let watcher = state.watchers.get(&conn.id).ok_or(Refusal::InputUnavailable)?;
        if !state.drives(conn.id) || !watcher.may_start_driving(self.session()) {
            return Err(Refusal::InputUnavailable);
        }
        let _lead = self.lead.lock().unwrap();
        paste.observed_output = state.applied;
        conn.checked_paste.dispatch(&self.link(), paste)
    }
}
