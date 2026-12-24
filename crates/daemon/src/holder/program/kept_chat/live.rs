//! Revalidate private observations against the foreground process before a native fork.

use super::{Active, Files, Image, Seen, TokenHash, chat, observe, os};
use crate::holder::checked_folder::CheckedFolder;
use crate::holder::program::source::{ProcessSnapshot, foreground};
use crate::holder::{agent_executable, program};
use anyhow::{Context as _, Result, ensure};
use std::path::Path;

const CHANGED: &str = "the foreground agent or its conversation changed";

/// One private launch plan, valid only while the same process, chat and folder remain.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Live {
    /// Native arguments, including the private UUID. Never display these directly.
    pub(crate) command: Vec<String>,
    /// Absolute current folder of the agent.
    pub(crate) folder: String,
    pub(crate) directory: CheckedFolder,
    pub(crate) source: ProcessSnapshot,
    hash: TokenHash,
    session: u32,
    active: Active,
}

/// Resolve on the blocking pool. Recheck after executable lookup and filesystem reads.
pub(crate) fn live(home: &Path, hash: TokenHash, session: u32) -> Result<Live> {
    let source = lookup(home, hash, session)?;
    source.recheck(home, hash, session)?;
    Ok(source)
}

impl Live {
    /// A different launch, image, effective UUID or directory invalidates the plan.
    pub(crate) fn recheck(&self, home: &Path, hash: TokenHash, session: u32) -> Result<()> {
        ensure!(self.hash == hash && self.session == session, CHANGED);
        ensure!(*self == lookup(home, hash, session)?, CHANGED);
        Ok(())
    }
}

fn lookup(home: &Path, hash: TokenHash, session: u32) -> Result<Live> {
    let files = Files::new(home, hash);
    let active = files.active().context("no supported interactive agent in the foreground")?;
    let source = ProcessSnapshot::capture(session)?;
    let group = active.process.group;
    let (image, agent) = current_agent(session, &active)?;
    let executable = agent_executable(&agent.command).context("the agent program is unavailable")?;
    let (folder, directory) = source.folder().context("the agent's folder is unavailable")?;
    ensure!(files.active().as_ref() == Some(&active), CHANGED);
    let chat = chat(&active, files.report()).context("the agent has no saved conversation")?;
    let id = chat.id.context("the agent has no saved conversation")?;
    let command = agent.fork_command(executable, &id).context("this agent cannot fork conversations")?;
    ensure!(Image::of(group) == image && foreground(session, group), CHANGED);
    Ok(Live { command, folder, directory, source, hash, session, active })
}

fn current_agent(session: u32, active: &Active) -> Result<(Image, &'static super::Agent)> {
    let group = active.process.group;
    ensure!(foreground(session, group), CHANGED);
    let image = Image::of(group);
    ensure!(active.image.is_some() && active.image == image.fingerprint(), CHANGED);
    ensure!(image.started == Some(active.process.started), CHANGED);
    let args = os::arguments(group).context(CHANGED)?;
    let program = program::resolve(&image, || args.clone(), |arg| os::is_file(group, arg)).context(CHANGED)?;
    let seen = Seen { image, program };
    let agent = super::recognise(&seen).context(CHANGED)?;
    let current = observe(group, &seen, agent, &args, active.agent.parts().1).context(CHANGED)?;
    ensure!(*active == current, CHANGED);
    Ok((seen.image, agent))
}
