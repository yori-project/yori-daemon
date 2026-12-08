//! The devices an invitation of this client's let in:
//! each joiner whose six digits a person here confirmed is remembered in
//! the home's chat folder as let into the invite's session, so this
//! home's client adds it to the session's chat once it waits there.

use super::folder::sessions::let_in::{LetIn, let_in};
use crate::v17::Core;
use crate::{Error, InviteEvent, JoinId, SessionId};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Where an invitation's events go on their way to `events`: each join
/// let in is remembered before it is told.
pub(crate) fn remembering_let_ins(
    runtime: &tokio::runtime::Runtime,
    core: &Arc<Core>,
    session: SessionId,
    events: mpsc::Sender<InviteEvent>,
) -> mpsc::Sender<InviteEvent> {
    let (told, mut from_invitation) = mpsc::channel(INVITE_EVENTS);
    let mut joins =
        Joins { home: core.chat_home().to_path_buf(), machine: core.machine_key(), session, asked: HashMap::new() };
    runtime.spawn(async move {
        while let Some(event) = from_invitation.recv().await {
            let notice = joins.saw(&event).await;
            for event in [Some(event), notice].into_iter().flatten() {
                if events.send(event).await.is_err() {
                    return;
                }
            }
        }
    });
    told
}

/// An invitation's joins asked about and not ended yet, and where one let
/// in is remembered.
struct Joins {
    home: PathBuf,
    machine: Result<[u8; 32], Error>,
    session: SessionId,
    /// Each join's device key, as the machine proved it.
    asked: HashMap<JoinId, [u8; 32]>,
}

impl Joins {
    /// Notes what `event` says; a notice to show if a joiner let in
    /// couldn't be remembered.
    async fn saw(&mut self, event: &InviteEvent) -> Option<InviteEvent> {
        match event {
            InviteEvent::JoinRequest { join, key: Some(key), .. } => {
                self.asked.insert(*join, *key);
                None
            }
            InviteEvent::NotLetIn { join, .. } => {
                self.asked.remove(join);
                None
            }
            InviteEvent::Joined { join } => {
                let key = self.asked.remove(join)?;
                let machine = self.machine.clone().ok()?;
                remember(self.home.clone(), LetIn::into_session(machine, &self.session, key)).await
            }
            _ => None,
        }
    }
}

/// How many of an invitation's events wait between it and its caller.
const INVITE_EVENTS: usize = 64;

/// Remembers `let_in`; a notice to show if it couldn't be.
async fn remember(home: PathBuf, let_in_one: LetIn) -> Option<InviteEvent> {
    let remembered = tokio::task::spawn_blocking(move || let_in(&home, let_in_one)).await;
    let why = match remembered {
        Ok(Ok(())) => return None,
        Ok(Err(failure)) => failure.to_string(),
        Err(_) => "this client stopped".to_string(),
    };
    Some(InviteEvent::Notice(format!(
        "they're let in, but this client couldn't remember it for the session's chat ({why}): \
         they wait there until someone adds them"
    )))
}
