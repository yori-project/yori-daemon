use super::StartProgram;
use crate::Daemon;
use crate::conn::Conn;
use crate::terminal::{Place, Terminal};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) enum StartFailure {
    Refused(anyhow::Error),
    Uncertain,
}

#[derive(Clone, Default)]
pub(super) struct Dispatch {
    sent: Arc<AtomicBool>,
    refused: Arc<AtomicBool>,
}

impl Dispatch {
    pub(super) fn sent(&self) {
        self.sent.store(true, Ordering::Release);
    }

    pub(super) fn refused(&self) {
        self.refused.store(true, Ordering::Release);
    }

    fn failure(&self, error: anyhow::Error) -> StartFailure {
        if !self.sent.load(Ordering::Acquire) || self.refused.load(Ordering::Acquire) {
            StartFailure::Refused(error)
        } else {
            StartFailure::Uncertain
        }
    }
}

impl Daemon {
    pub(crate) async fn start_checked(
        &self,
        place: Place,
        conn: &Conn,
        mut program: StartProgram,
    ) -> Result<Arc<Terminal>, StartFailure> {
        let dispatch = Dispatch::default();
        program.dispatch = Some(dispatch.clone());
        self.start_for(place, conn, program).await.map_err(|error| dispatch.failure(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definite_refusals_preserve_reason_and_only_lost_replies_are_uncertain() {
        let dispatch = Dispatch::default();
        assert!(matches!(dispatch.failure(anyhow::anyhow!("private source required")), StartFailure::Refused(_)));
        let queued = dispatch.clone();
        queued.sent();
        for reason in ["holder reply lost", "record write failed"] {
            assert!(matches!(dispatch.failure(anyhow::anyhow!(reason)), StartFailure::Uncertain));
        }
        queued.refused();
        assert!(matches!(dispatch.failure(anyhow::anyhow!("holder reported SpawnFailed")), StartFailure::Refused(_)));
    }
}
