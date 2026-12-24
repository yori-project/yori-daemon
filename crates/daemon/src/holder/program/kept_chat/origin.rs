//! A fork's private parent follows its launch, including through recovery.

use super::{Agent, agent};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Only the holder consumes this spawn entry. It must never reach the program.
pub(crate) const EXCLUSION_ENV: &str = "YORI_CHAT_EXCLUSION";

/// Canonical parent UUID, never an active conversation or reservation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct ForkOrigin(String);

impl ForkOrigin {
    /// Pass the exclusion privately to the holder of a recovered chat.
    pub(crate) fn environment(&self) -> (String, String) {
        (EXCLUSION_ENV.into(), self.0.clone())
    }

    /// Only a complete UUID can name an excluded parent.
    pub(super) fn parse(value: &str) -> Option<Self> {
        agent::uuid(value).map(Self)
    }

    /// Compare after canonicalising both the parent and the reported ID.
    pub(super) fn excludes(&self, canonical: &str) -> bool {
        self.0 == canonical
    }

    /// Reject ambiguous or malformed lineage before the holder starts the program.
    pub(super) fn launch(command: &[String], env: &[(String, String)]) -> Result<Option<Self>> {
        let mut origin = fork_origin(command);
        for (_, value) in env.iter().filter(|(key, _)| key == EXCLUSION_ENV) {
            let inherited = Self::parse(value).context("invalid chat exclusion")?;
            ensure!(origin.as_ref().is_none_or(|o| o == &inherited), "conflicting chat exclusions");
            origin = Some(inherited);
        }
        Ok(origin)
    }
}

impl TryFrom<String> for ForkOrigin {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or("invalid chat exclusion")
    }
}

/// The private exclusion for an exact native fork command, including an absolute program path.
pub(crate) fn fork_origin(command: &[String]) -> Option<ForkOrigin> {
    let (agent, args) = descriptor(command)?;
    agent.origin(args)
}

/// The public command for a native fork, built only from the shipped descriptor.
pub(crate) fn fork_command_shown(command: &[String]) -> Option<String> {
    let (agent, args) = descriptor(command)?;
    agent.origin(args)?;
    Some(agent.fork_command(agent.command.clone(), "<private>")?.join(" "))
}

fn descriptor(command: &[String]) -> Option<(&'static Agent, &[String])> {
    let (program, args) = command.split_first()?;
    Some((agent::named(Path::new(program).file_name()?.to_str()?)?, args))
}
