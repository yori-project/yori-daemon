//! The shipped agents' interactive forms. No command or argument from a report is executed.

use super::ForkOrigin;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub(crate) struct Agent {
    pub(crate) id: String,
    pub(crate) command: String,
    pub(crate) resume: String,
    pub(crate) picker: bool,
    fork: Option<Fork>,
    with_id: Vec<String>,
    interactive: Vec<String>,
}

#[derive(Deserialize)]
struct Fork {
    option: String,
    suffix: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    agent: Vec<Agent>,
}

static CATALOG: LazyLock<Catalog> =
    LazyLock::new(|| toml::from_str(include_str!("agents.toml")).expect("the shipped agent forms are tested"));

pub(crate) fn named(command: &str) -> Option<&'static Agent> {
    CATALOG.agent.iter().find(|a| a.command == command)
}

pub(crate) fn known(id: &str) -> Option<&'static Agent> {
    CATALOG.agent.iter().find(|a| a.id == id)
}

pub(super) enum Interactive {
    Unidentified,
    Exact(String),
    Fork(ForkOrigin),
}

impl Agent {
    /// Build only the native form recognised by this descriptor.
    pub(super) fn fork_command(&self, program: String, id: &str) -> Option<Vec<String>> {
        let fork = self.fork.as_ref()?;
        let mut command = vec![program, fork.option.clone(), id.into()];
        command.extend(fork.suffix.clone());
        Some(command)
    }

    /// Match the complete argument list, both at launch and in a foreground probe.
    pub(super) fn origin(&self, args: &[impl AsRef<[u8]>]) -> Option<ForkOrigin> {
        let fork = self.fork.as_ref()?;
        let [option, id, rest @ ..] = args else { return None };
        if option.as_ref() != fork.option.as_bytes()
            || !rest.iter().map(AsRef::as_ref).eq(fork.suffix.iter().map(String::as_bytes))
        {
            return None;
        }
        ForkOrigin::parse(std::str::from_utf8(id.as_ref()).ok()?)
    }

    /// A fork's argument names its parent, never its own chat.
    pub(super) fn interactive(&self, args: &[Vec<u8>]) -> Option<Interactive> {
        if let Some(origin) = self.origin(args) {
            return Some(Interactive::Fork(origin));
        }
        self.ordinary(args)
    }

    fn ordinary(&self, args: &[Vec<u8>]) -> Option<Interactive> {
        match args {
            [] => Some(Interactive::Unidentified),
            [arg] => {
                let option = std::str::from_utf8(arg).ok()?;
                let accepts = self.interactive.iter().any(|v| v == option) || (self.picker && option == self.resume);
                accepts.then_some(Interactive::Unidentified)
            }
            [arg, value] => self.explicit_id(arg, value).map(Interactive::Exact),
            _ => None,
        }
    }

    fn explicit_id(&self, arg: &[u8], value: &[u8]) -> Option<String> {
        let option = std::str::from_utf8(arg).ok()?;
        if option != self.resume && !self.with_id.iter().any(|v| v == option) {
            return None;
        }
        uuid(std::str::from_utf8(value).ok()?)
    }
}

/// A canonical UUID is a single literal argument, never a flag or session name.
pub(super) fn uuid(value: &str) -> Option<String> {
    let valid = value.len() == 36
        && value.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    valid.then(|| value.to_ascii_lowercase())
}
