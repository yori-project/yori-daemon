//! Local command hook. The agent's JSON is untrusted and may include private text.

use super::{Files, Process, Report, agent, os};
use crate::holder::sweep::{self, TokenHash};
use anyhow::Result;
use serde::Deserialize;
use std::io::Read;
use std::path::Path;

const MAX_INPUT: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Input {
    session_id: Option<String>,
    #[serde(alias = "conversationId")]
    conversation_id: Option<String>,
    #[serde(rename = "rootConversationId")]
    root: Option<String>,
    agent_id: Option<String>,
    agent_type: Option<String>,
}

/// Accept an agent's session-start or status-line event from this terminal.
/// Outside an interactive Yori agent this is a silent no-op.
pub fn remember_chat(home: &Path, input: impl Read) -> Result<()> {
    let Ok(token) = std::env::var(sweep::TOKEN_VAR) else { return Ok(()) };
    if !sweep::is_token(&token) {
        return Ok(());
    }
    let Some((process, agent)) = foreground() else { return Ok(()) };
    let mut bytes = Vec::new();
    input.take(MAX_INPUT + 1).read_to_end(&mut bytes)?;
    let Some(id) = reported(&bytes) else { return Ok(()) };
    if foreground().as_ref() != Some(&(process, agent)) {
        return Ok(());
    }
    let files = Files::new(home, TokenHash::of(&token));
    if files.report().is_some_and(|r| r.process == process && r.agent == agent && r.id == id) {
        return Ok(());
    }
    files.remember(&Report { process, agent: agent.into(), id })
}

/// A hook runner may put its shell in a separate process group. Walk
/// through launchers to the nearest agent, which must own the foreground.
fn foreground() -> Option<(Process, &'static str)> {
    const MAX_PARENTS: usize = 4;
    let mut pid = std::process::id();
    for _ in 0..MAX_PARENTS {
        pid = os::parent_of(pid)?;
        if pid <= 1 {
            break;
        }
        let name = super::super::of_pid(pid)?;
        if let Some(agent) = agent::named(name.script.as_ref().unwrap_or(&name.name)) {
            let process = Process { group: pid, started: os::started(pid)? };
            return (os::foreground_group(pid)? == pid).then_some((process, &agent.id));
        }
    }
    None
}

pub(super) fn reported(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_INPUT as usize {
        return None;
    }
    let event: Input = serde_json::from_slice(bytes).ok()?;
    if event.agent_id.is_some() || event.agent_type.is_some() {
        return None;
    }
    let id = event.conversation_id.as_ref().or(event.session_id.as_ref())?;
    if [event.root.as_ref(), event.session_id.as_ref()].into_iter().flatten().any(|other| other != id) {
        return None;
    }
    agent::uuid(id)
}
