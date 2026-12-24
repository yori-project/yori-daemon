//! Reviewed private agent handover. None of these operations retries after reconnecting.

mod types;

use crate::{Client, Started};
pub use types::{
    HandoverCommand, HandoverError, HandoverPasted, HandoverRefusal, HandoverSource, HandoverSourceRequest,
    HandoverStarted, HandoverTarget, ReviewedBrief, StartHandover,
};
use yori_proto::agent_handover as proto;

impl Client {
    /// Observe an exact private source before reviewing a brief on this connection.
    pub async fn observe_handover_source(
        &self,
        source: HandoverSourceRequest,
    ) -> Result<HandoverSource, HandoverError> {
        let source = source.into_proto()?;
        let core = self.core.clone();
        self.runtime
            .run(async move {
                let link = core.current().map_err(HandoverError::Transport)?;
                let reply = core.handover_ask(&link, proto::Ask::Observe(source)).await?;
                match reply {
                    proto::Reply::Source(inner) => Ok(HandoverSource { inner, link }),
                    other => Err(HandoverError::unexpected(other)),
                }
            })
            .await
            .map_err(HandoverError::Transport)?
    }

    /// Directly launch the installed command. A lost result may leave a real destination.
    pub async fn start_handover(&self, request: StartHandover) -> Result<HandoverStarted, HandoverError> {
        let command = request.command.into_proto()?;
        let core = self.core.clone();
        self.runtime
            .run(async move {
                let link = request.source.link;
                let start = proto::Start {
                    source: request.source.inner,
                    command,
                    cols: request.size.cols,
                    rows: request.size.rows,
                    keep: request.keep,
                };
                match core.handover_ask(&link, proto::Ask::Start(start)).await? {
                    proto::Reply::Started(inner) => {
                        let target = HandoverTarget { inner, link };
                        let started = Started { session: target.session(), terminal: target.terminal() };
                        Ok(HandoverStarted { started, target })
                    }
                    other => Err(HandoverError::unexpected(other)),
                }
            })
            .await
            .map_err(HandoverError::Transport)?
    }

    /// Paste once after the user confirms the intended prompt is ready; never add Enter.
    /// The receipt confirms PTY bytes, not agent acceptance. Normal terminal history and
    /// agent storage can retain text after paste. Never automatically retry any failure.
    pub async fn paste_handover(
        &self,
        target: &HandoverTarget,
        brief: ReviewedBrief,
    ) -> Result<HandoverPasted, HandoverError> {
        let core = self.core.clone();
        let link = target.link.clone();
        let paste = proto::Paste { target: target.inner.clone(), brief: brief.0 };
        let expected = paste.brief.as_str().len();
        self.runtime
            .run(async move {
                match core.handover_ask(&link, proto::Ask::Paste(paste)).await? {
                    proto::Reply::Pasted { bytes_written } if bytes_written as usize == expected => {
                        Ok(HandoverPasted { bytes_written })
                    }
                    other => Err(HandoverError::unexpected(other)),
                }
            })
            .await
            .map_err(HandoverError::Transport)?
    }
}
