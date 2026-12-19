//! Foreground observations for kept terminals. A hook may supply the
//! conversation but only the holder can say which process had the pane.

mod agent;
mod files;
mod hook;

pub(crate) use agent::Agent;
pub(crate) use files::{Files, prune};
pub use hook::remember_chat;

use super::{Image, Seen, Slow, os};
use crate::holder::sweep::TokenHash;
use agent::Interactive;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
struct Process {
    group: u32,
    started: u64,
}

#[derive(Serialize, Deserialize)]
struct Active {
    process: Process,
    agent: String,
    id: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Report {
    process: Process,
    agent: String,
    id: String,
}

pub(crate) struct Chat {
    pub(crate) agent: &'static Agent,
    pub(crate) id: Option<String>,
}

pub(crate) fn saved(home: &Path, hash: TokenHash) -> Option<Chat> {
    let files = Files::new(home, hash);
    let active = files.active()?;
    let agent = agent::known(&active.agent)?;
    let report = files.report().filter(|r| r.process == active.process && r.agent == active.agent);
    let id = match report.map(|r| r.id).or(active.id) {
        Some(id) => Some(agent::uuid(&id)?),
        None if agent.picker => None,
        None => return None,
    };
    Some(Chat { agent, id })
}

/// Called by the existing foreground probe only on a change of process.
pub(super) fn changed(
    files: &Files,
    group: Option<u32>,
    previous: Option<&Seen>,
    seen: Option<&Seen>,
    slow: &Slow,
) -> anyhow::Result<()> {
    let observed = group.zip(seen).and_then(|(pid, seen)| observe(pid, seen, slow));
    if let Some(active) = observed {
        if let Err(error) = files.observe(&active) {
            files.clear_active()?;
            return Err(error);
        }
    } else if previous.and_then(recognise).is_some() {
        files.clear_active()?;
    }
    Ok(())
}

fn recognise(seen: &Seen) -> Option<&'static Agent> {
    let program = &seen.program;
    agent::named(program.script.as_ref().unwrap_or(&program.name))
}

fn observe(group: u32, seen: &Seen, slow: &Slow) -> Option<Active> {
    let agent = recognise(seen)?;
    let process = Process { group, started: seen.image.started? };
    let args = slow.run(move || os::arguments(group))??;
    if Image::of(group) != seen.image {
        return None;
    }
    let offset = if seen.program.script.is_some() { 2 } else { 1 };
    let id = match agent.interactive(args.get(offset..)?)? {
        Interactive::Unidentified => None,
        Interactive::Exact(id) => Some(id),
    };
    Some(Active { process, agent: agent.id.clone(), id })
}

#[cfg(test)]
mod tests;
