use crate::link::Link;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::oneshot;
use yori_proto::agent_handover::Refusal;
use yori_proto::holder::checked::{CheckedPaste, PasteResult};

#[derive(Default)]
pub(crate) struct ConnectionPaste(Mutex<State>);

#[derive(Default)]
struct State {
    closed: bool,
    active: Option<Active>,
}

struct Active {
    link: Weak<Link>,
    request: u64,
    caller: u64,
}

pub(crate) struct Flight {
    connection: Arc<ConnectionPaste>,
    request: u64,
}

impl ConnectionPaste {
    pub(crate) fn dispatch(
        self: &Arc<Self>,
        link: &Arc<Link>,
        paste: CheckedPaste,
    ) -> Result<(Flight, oneshot::Receiver<PasteResult>), Refusal> {
        let mut state = self.0.lock().unwrap();
        if state.closed || state.active.is_some() {
            return Err(Refusal::InputUnavailable);
        }
        let request = paste.request;
        let active = Active { link: Arc::downgrade(link), request, caller: paste.origin.caller };
        let answer = link.checked_paste(paste)?;
        state.active = Some(active);
        Ok((Flight { connection: self.clone(), request }, answer))
    }

    pub(crate) fn close(&self) {
        let mut state = self.0.lock().unwrap();
        state.closed = true;
        if let Some(active) = &state.active {
            active.cancel();
        }
    }
}

impl Active {
    fn cancel(&self) {
        if let Some(link) = self.link.upgrade() {
            link.cancel_checked_paste(self.request, self.caller);
        }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        let mut state = self.connection.0.lock().unwrap();
        if state.active.as_ref().is_some_and(|active| active.request == self.request)
            && let Some(active) = state.active.take()
        {
            active.cancel();
        }
    }
}
