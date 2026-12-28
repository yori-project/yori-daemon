//! The steps this release has. Adding one: its line in [`STEPS`].

use anyhow::Result;
use std::path::Path;
use yori_setup::agents::{self, Agents};
use yori_setup::command::{self, Command};
use yori_setup::{Environment, Step};

pub(super) struct Facts {
    pub(super) id: &'static str,
    pub(super) revision: u32,
    pub(super) title: &'static str,
    pub(super) line: &'static str,
    /// Whether it may say it needs setup, or is only offered.
    pub(super) asks: bool,
    /// The step in Yori's home, for a person with that environment. An error
    /// where it can't apply: a scratch or preview home.
    pub(super) at: fn(&Path, &Environment) -> Result<Box<dyn Step>>,
}

pub(super) const STEPS: &[Facts] = &[
    Facts {
        id: agents::ID,
        revision: agents::REVISION,
        title: agents::TITLE,
        line: agents::LINE,
        asks: true,
        at: agents_at,
    },
    Facts {
        id: command::ID,
        revision: command::REVISION,
        title: command::TITLE,
        line: command::LINE,
        asks: false,
        at: command_at,
    },
];

pub(super) fn facts(id: &str) -> Option<&'static Facts> {
    STEPS.iter().find(|step| step.id == id)
}

fn agents_at(home: &Path, environment: &Environment) -> Result<Box<dyn Step>> {
    let yori = crate::programs_folder::yori(home)?;
    Ok(Box::new(Agents::at(agents::Place::real(&yori, environment.clone())?)))
}

fn command_at(home: &Path, environment: &Environment) -> Result<Box<dyn Step>> {
    let yori = crate::programs_folder::yori(home)?;
    Ok(Box::new(Command::at(command::Place::real(&yori, environment.clone())?)))
}
