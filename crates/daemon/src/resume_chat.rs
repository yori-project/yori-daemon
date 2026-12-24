//! Startup recovery for a kept terminal after its holder is known to be gone.

use crate::Daemon;
use crate::grant::{RecordedStarter, Starter};
use crate::holder::{self, program::kept_chat, sweep::TokenHash};
use crate::log::log;
use crate::session::Kept;
use crate::start_terminal::{StartOrigin, StartProgram};
use crate::state::TerminalEntry;
use std::path::Path;
use yori_net::PublicKey;
use yori_proto::Conversation;

impl Daemon {
    /// A refused or unrecognised resume leaves the ordinary shell path intact.
    pub(crate) async fn resume_kept_chat(&self, kept: &Kept, entry: &TerminalEntry, home: &Path) -> bool {
        let (Some(hash), Some(folder)) = (entry.token_hash, entry.folder.clone()) else { return false };
        if entry.parent.is_some() || entry.outlive || !self.private_owner(kept.session, entry.started_by) {
            return false;
        }
        let root = home.to_owned();
        let original = folder.clone();
        let plan = tokio::task::spawn_blocking(move || plan(&root, hash, &original)).await;
        let Ok(Some(Resume { command, conversation, exclusion })) = plan else { return false };
        let reserve = |sessions: &mut crate::session::Sessions| Ok(sessions.begin_adopted(Some(kept), ""));
        let lost = Some((entry.id, hash));
        let Ok((place, _, _begun, _conversation)) = self.reserve_conversation(conversation, lost, reserve) else {
            return false;
        };
        let starter = (entry.started_by, entry.started_name.clone());
        let mut program = StartProgram::new(Some(command), Some(folder), (80, 24), true);
        program.chat_exclusion = exclusion;
        let origin = StartOrigin { starter, person: None };
        match self.spawn_configured(place, origin, program, None).await {
            Ok(_) => true,
            Err(_) => {
                log!(self.config.log, "yori: could not start the kept chat, opening a shell");
                false
            }
        }
    }

    fn private_owner(&self, session: u64, starter: RecordedStarter) -> bool {
        if self.identity.set_aside().is_some() || self.sessions.lock().unwrap().is_shared(session) {
            return false;
        }
        match starter {
            RecordedStarter::Named(Starter::ThisMachine) => self.identity.read(|_| ()).is_some(),
            RecordedStarter::Named(Starter::Key(bytes)) => PublicKey::from_bytes(bytes)
                .ok()
                .and_then(|key| self.identity.trusted(&key))
                .is_some_and(|trusted| trusted.owner),
            _ => false,
        }
    }

    /// A crashed holder cannot clean up launches of terminals that were not kept.
    pub(crate) async fn prune_kept_chats(&self, home: &Path) {
        if !self.holders.unanswered.lock().unwrap().is_empty()
            || self.sessions_there().is_none()
            || self.sessions_set_aside()
        {
            return;
        }
        let terminals = self.sessions.lock().unwrap().terminals();
        let live = terminals.iter().filter_map(|t| t.token_hash()).collect();
        let root = home.to_owned();
        if !matches!(tokio::task::spawn_blocking(move || kept_chat::prune(&root, live)).await, Ok(Ok(()))) {
            log!(self.config.log, "yori: could not clean up chat recovery files");
        }
    }
}

struct Resume {
    command: Vec<String>,
    conversation: Option<Conversation>,
    exclusion: Option<kept_chat::ForkOrigin>,
}

fn plan(home: &Path, hash: TokenHash, folder: &str) -> Option<Resume> {
    let chat = kept_chat::saved(home, hash)?;
    // A picker could reopen the excluded parent without a verified child.
    if chat.exclusion.is_some() && chat.id.is_none() {
        return None;
    }
    if folder.ends_with('…') || !Path::new(folder).is_absolute() || !Path::new(folder).is_dir() {
        return None;
    }
    let program = holder::agent_executable(&chat.agent.command)?;
    let mut command = vec![program, chat.agent.resume.clone()];
    let conversation = chat.id.map(|id| {
        command.push(id.clone());
        Conversation { program: chat.agent.id.clone(), id }
    });
    Some(Resume { command, conversation, exclusion: chat.exclusion })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn recovery_requires_a_known_owner_and_an_unshared_session() {
        let daemon = Daemon::new();
        let local = RecordedStarter::Named(Starter::ThisMachine);
        assert!(daemon.private_owner(1, local));
        for starter in
            [RecordedStarter::Unnamed, RecordedStarter::Unknown, RecordedStarter::Named(Starter::Key([9; 32]))]
        {
            assert!(!daemon.private_owner(1, starter));
        }
        daemon.sessions.lock().unwrap().set_shared([1].into());
        assert!(!daemon.private_owner(1, local));
        assert!(daemon.private_owner(2, local));
    }
}
