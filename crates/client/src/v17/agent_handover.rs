use super::{Core, link::Link, speech::Speech};
use crate::Error;
use crate::agent_handover::{HandoverError, HandoverRefusal};
use std::sync::Arc;
use yori_proto::{
    ClientMsg, ServerMsg,
    agent_handover::{Ask, Reply},
    capability,
};

impl Core {
    pub(crate) async fn handover_ask(&self, link: &Arc<Link>, ask: Ask) -> Result<Reply, HandoverError> {
        let current = self.current().map_err(HandoverError::Transport)?;
        if !Arc::ptr_eq(link, &current) {
            return Err(HandoverError::Transport(Error::Disconnected));
        }
        if !supported(link, &ask) {
            return Err(HandoverError::Refused(HandoverRefusal::Unsupported));
        }
        let id = self.id();
        let answer = link.ask(id, ClientMsg::AgentHandover { id, ask }).await.map_err(HandoverError::Transport)?;
        match answer {
            ServerMsg::AgentHandover { reply, .. } => Ok(reply),
            _ => Err(HandoverError::Transport(Error::NotAnswered("unexpected checked handover response".into()))),
        }
    }
}

fn supported(link: &Link, ask: &Ask) -> bool {
    let has = |name: &str| link.capabilities.iter().any(|listed| listed == name);
    matches!(link.speech, Speech::One)
        && has(capability::CHECKED_AGENT_HANDOVER)
        && (!matches!(ask, Ask::Paste(_)) || has(capability::CHECKED_HANDOVER_PASTE))
}
