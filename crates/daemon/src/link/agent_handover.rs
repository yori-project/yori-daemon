use super::Link;
use tokio::sync::oneshot;
use yori_proto::agent_handover::Refusal;
use yori_proto::holder::{
    ToHolder,
    checked::{CheckedPaste, PasteResult},
};

#[cfg(test)]
mod tests;

pub(super) struct PendingPaste {
    pub(super) terminal: u64,
    answer: oneshot::Sender<PasteResult>,
}

impl Link {
    pub(crate) fn checked_paste(&self, paste: CheckedPaste) -> Result<oneshot::Receiver<PasteResult>, Refusal> {
        let mut inner = self.inner.lock().unwrap();
        if inner.cut() || inner.closed {
            return Err(Refusal::TargetUnavailable);
        }
        if inner.checked_pastes.values().any(|pending| pending.terminal == paste.terminal)
            || inner.input.get(&paste.terminal).is_some_and(|waiting| !waiting.checked_idle())
            || inner.held.contains_key(&paste.terminal)
        {
            return Err(Refusal::InputUnavailable);
        }
        let (answer, result) = oneshot::channel();
        let request = paste.request;
        let terminal = paste.terminal;
        self.out.send(ToHolder::CheckedPaste(paste)).map_err(|_| Refusal::TargetUnavailable)?;
        inner.checked_pastes.insert(request, PendingPaste { terminal, answer });
        Ok(result)
    }

    pub(super) fn checked_pasted(&self, request: u64, result: PasteResult) {
        if let Some(pending) = self.inner.lock().unwrap().checked_pastes.remove(&request) {
            let _ = pending.answer.send(result);
        }
    }

    pub(crate) fn cancel_checked_paste(&self, request: u64, caller: u64) {
        let inner = self.inner.lock().unwrap();
        if !inner.cut() && inner.checked_pastes.contains_key(&request) {
            let _ = self.out.send(ToHolder::CancelCheckedPaste { request, caller });
        }
    }
}
