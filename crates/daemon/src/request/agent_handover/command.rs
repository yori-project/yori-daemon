use crate::holder::checked_command;
use anyhow::Result;
use yori_proto::agent_handover::Command;
use yori_proto::holder::checked::InstalledCommandCheck;

/// An installed command checked without interpreting any argument as shell input.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct InstalledCommand {
    command: Command,
    identity: InstalledCommandCheck,
}

impl InstalledCommand {
    pub(crate) fn capture(command: Command) -> Result<Self> {
        let identity = checked_command::capture(command.executable().as_ref())?;
        Ok(Self { command, identity })
    }

    pub(crate) fn recheck(&self) -> Result<()> {
        checked_command::recheck(self.command.executable().as_ref(), &self.identity)
    }

    pub(crate) fn command(&self) -> &Command {
        &self.command
    }

    pub(crate) fn check(&self) -> InstalledCommandCheck {
        self.identity.clone()
    }
}

#[cfg(test)]
mod tests;
