//! Foreground observations for kept terminals. A hook may supply the
//! conversation but only the holder can say which process had the pane.

mod agent;
mod files;
mod hook;
mod live;
mod origin;

pub(crate) use agent::Agent;
pub(crate) use files::{Files, prune};
pub use hook::remember_chat;
pub(crate) use live::{Live, live};
#[cfg(test)]
use origin::fork_origin;
pub(crate) use origin::{EXCLUSION_ENV, ForkOrigin, fork_command_shown};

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

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Active {
    process: Process,
    // Earlier holders can still supply recovery, but cannot prove a live image.
    image: Option<[u8; 32]>,
    agent: ObservedAgent,
    id: Option<String>,
}

// An old reader requires a string. It must reject the entire fork record
// rather than overlook the exclusion when interpreting a hook.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
enum ObservedAgent {
    Ordinary(String),
    Fork { name: String, fork_parent: ForkOrigin },
}

impl ObservedAgent {
    fn parts(&self) -> (&str, Option<&ForkOrigin>) {
        match self {
            Self::Ordinary(name) => (name, None),
            Self::Fork { name, fork_parent } => (name, Some(fork_parent)),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Report {
    process: Process,
    agent: String,
    id: String,
}

/// What a kept terminal can reopen after applying the launch's exclusion.
pub(crate) struct Chat {
    /// The recognised interactive program.
    pub(crate) agent: &'static Agent,
    /// The canonical UUID, if the agent has a known chat of its own.
    pub(crate) id: Option<String>,
    /// Retained across recovery and foreground changes.
    pub(crate) exclusion: Option<ForkOrigin>,
}

/// Resolve the last observation, including any matching local hook.
pub(crate) fn saved(home: &Path, hash: TokenHash) -> Option<Chat> {
    let files = Files::new(home, hash);
    chat(&files.active()?, files.report())
}

fn chat(active: &Active, report: Option<Report>) -> Option<Chat> {
    let (name, exclusion) = active.agent.parts();
    let agent = agent::known(name)?;
    let report = report.filter(|r| r.process == active.process && r.agent == name);
    // A matching hook supersedes argv, even when it disqualifies this chat.
    let candidate = report.as_ref().map(|r| &r.id).or(active.id.as_ref());
    let id = match candidate {
        Some(id) => Some(agent::uuid(id)?),
        None => None,
    }
    .filter(|id| !exclusion.is_some_and(|parent| parent.excludes(id)));
    (id.is_some() || agent.picker).then(|| Chat { agent, id, exclusion: exclusion.cloned() })
}

/// Called by the existing foreground probe only on a change of process.
pub(super) fn changed(
    files: &Files,
    group: Option<u32>,
    previous: Option<&Seen>,
    seen: Option<&Seen>,
    slow: &Slow,
) -> anyhow::Result<()> {
    let observed = group.zip(seen).and_then(|(pid, seen)| {
        let agent = recognise(seen)?;
        let args = slow.run(move || os::arguments(pid))??;
        let active = observe(pid, seen, agent, &args, files.exclusion.as_ref())?;
        (Image::of(pid) == seen.image).then_some(active)
    });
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

fn observe(group: u32, seen: &Seen, agent: &Agent, args: &[Vec<u8>], exclusion: Option<&ForkOrigin>) -> Option<Active> {
    let process = Process { group, started: seen.image.started? };
    let offset = if seen.program.script.is_some() { 2 } else { 1 };
    let (id, parent) = match agent.interactive(args.get(offset..)?)? {
        Interactive::Unidentified => (None, exclusion.cloned()),
        Interactive::Exact(id) => (Some(id), exclusion.cloned()),
        Interactive::Fork(parent) if exclusion.is_none_or(|e| *e == parent) => (None, Some(parent)),
        Interactive::Fork(_) => return None,
    };
    let name = agent.id.clone();
    let agent = match parent {
        Some(fork_parent) => ObservedAgent::Fork { name, fork_parent },
        None => ObservedAgent::Ordinary(name),
    };
    Some(Active { process, image: seen.image.fingerprint(), agent, id })
}

#[cfg(test)]
mod tests;
