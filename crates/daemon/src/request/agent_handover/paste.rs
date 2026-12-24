use super::{HandoverSource, cancellation::Flight};
use crate::{Daemon, conn::Conn, request::checked_source::CheckedSource};
use tokio::sync::oneshot;
use yori_proto::agent_handover::{Paste, Refusal, Reply};
use yori_proto::holder::checked::{CheckedPaste, HandoverOrigin, PasteResult};

impl Daemon {
    pub(super) async fn paste_agent_handover(&self, conn: &Conn, paste: Paste) -> Reply {
        let prepared = self.prepare_handover_paste(conn, paste).await;
        let (_flight, answer) = match prepared {
            Ok(prepared) => prepared,
            Err(reason) => return Reply::Refused(reason),
        };
        match tokio::time::timeout(std::time::Duration::from_secs(4), answer).await {
            Ok(Ok(PasteResult::Complete { bytes_written })) => Reply::Pasted { bytes_written },
            Ok(Ok(PasteResult::Refused(reason))) => Reply::Refused(reason),
            Ok(Ok(PasteResult::Incomplete { bytes_written })) => Reply::Incomplete { bytes_written },
            _ => Reply::Incomplete { bytes_written: None },
        }
    }

    async fn prepare_handover_paste(
        &self,
        conn: &Conn,
        paste: Paste,
    ) -> Result<(Flight, oneshot::Receiver<PasteResult>), Refusal> {
        if !conn.grant.owns_machine() {
            return Err(Refusal::NotOwner);
        }
        let source = HandoverSource::observe(self, conn, paste.target.source.address.clone())
            .await
            .map_err(|_| Refusal::SourceUnavailable)?;
        if source.descriptor() != &paste.target.source {
            return Err(Refusal::SourceChanged);
        }
        let target = CheckedSource::lookup(self, conn, &yori_proto::id_address(paste.target.terminal))
            .map_err(|_| Refusal::TargetUnavailable)?;
        target.require_session(paste.target.session).map_err(|_| Refusal::TargetUnavailable)?;
        if target.token_hash().0 != *paste.target.launch.bytes() || target.terminal().parent().is_some() {
            return Err(Refusal::TargetUnavailable);
        }
        let link = target.terminal().link();
        if !link.hello.capabilities.iter().any(|capability| capability == yori_proto::capability::CHECKED_PTY_PASTE) {
            return Err(Refusal::Unsupported);
        }
        let request = link.reserve().map_err(|_| Refusal::TargetUnavailable)?;
        let payload = CheckedPaste {
            request,
            terminal: target.terminal().holder_id(),
            origin: HandoverOrigin { caller: conn.id, source: paste.target.source.observation },
            launch: paste.target.launch,
            observed_output: 0,
            brief: paste.brief,
        };
        let _authority = self.trust.changing.lock().await;
        source.recheck(self).await.map_err(|_| Refusal::SourceChanged)?;
        target.check_authority(self).map_err(|_| Refusal::NotOwner)?;
        let sessions = self.sessions.lock().unwrap();
        source.checked().check_locked(self, &sessions).map_err(|_| Refusal::SourceChanged)?;
        target.check_locked(self, &sessions).map_err(|_| Refusal::TargetUnavailable)?;
        target.terminal().commit_handover_paste(conn, payload)
    }
}
