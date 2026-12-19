//! The shipped agents' interactive forms. No command or argument from a report is executed.

use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub(crate) struct Agent {
    pub(crate) id: String,
    pub(crate) command: String,
    pub(crate) resume: String,
    pub(crate) picker: bool,
    with_id: Vec<String>,
    interactive: Vec<String>,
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
}

impl Agent {
    pub(super) fn interactive(&self, args: &[Vec<u8>]) -> Option<Interactive> {
        fn flag(arg: &[u8]) -> Option<&str> {
            std::str::from_utf8(arg).ok()
        }
        match args {
            [] => Some(Interactive::Unidentified),
            [arg] => {
                let option = flag(arg)?;
                let accepts = self.interactive.iter().any(|v| v == option) || (self.picker && option == self.resume);
                accepts.then_some(Interactive::Unidentified)
            }
            [arg, value] => {
                let option = flag(arg)?;
                if option != self.resume && !self.with_id.iter().any(|v| v == option) {
                    return None;
                }
                uuid(flag(value)?).map(Interactive::Exact)
            }
            _ => None,
        }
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
