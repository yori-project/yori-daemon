//! Reading the capability registry, a TOML file:
//!
//! ```toml
//! capability = [
//!     { name = "sessions", protocol = "client", release = "0.1.1" },
//! ]
//! ```

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use anyhow::{Context, bail};
use serde::Deserialize;

use crate::schema_check::package::is_protocol_name;

/// Every capability, in the registry's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registry {
    pub capabilities: Vec<Capability>,
}

/// One capability: what a peer says it can do, both ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Capability {
    /// Lower-case letters, digits and `-`, starting with a letter.
    pub name: String,
    /// The protocol it belongs to, as its packages name it (`client`).
    pub protocol: String,
    /// The release it came in.
    pub release: Release,
}

/// A release's version, `<major>.<minor>.<patch>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Release {
    major: u32,
    minor: u32,
    patch: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryFile {
    #[serde(default)]
    capability: Vec<CapabilityFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilityFile {
    name: String,
    protocol: String,
    release: String,
}

impl Registry {
    /// Reads and checks the registry at `path`.
    pub fn read(path: &Path) -> anyhow::Result<Registry> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Registry::parse(&text).with_context(|| format!("reading {}", path.display()))
    }

    /// Reads a registry, refusing a name listed twice and any name,
    /// protocol or release that isn't one.
    pub fn parse(text: &str) -> anyhow::Result<Registry> {
        let file: RegistryFile = toml::from_str(text)?;
        let mut seen = HashSet::new();
        let mut capabilities = Vec::with_capacity(file.capability.len());
        for entry in file.capability {
            if !seen.insert(entry.name.clone()) {
                bail!("capability \"{}\" is listed twice", entry.name);
            }
            capabilities.push(Capability::from_file(entry)?);
        }
        Ok(Registry { capabilities })
    }
}

impl Capability {
    fn from_file(entry: CapabilityFile) -> anyhow::Result<Capability> {
        if !is_capability_name(&entry.name) {
            bail!("capability \"{}\": a name is lower-case letters, digits and -, starting with a letter", entry.name);
        }
        if !is_protocol_name(&entry.protocol) {
            bail!("capability \"{}\": protocol \"{}\" isn't a protocol's name", entry.name, entry.protocol);
        }
        let Some(release) = Release::parse(&entry.release) else {
            bail!("capability \"{}\": release \"{}\" isn't <major>.<minor>.<patch>", entry.name, entry.release);
        };
        Ok(Capability { name: entry.name, protocol: entry.protocol, release })
    }
}

fn is_capability_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

impl Release {
    fn parse(text: &str) -> Option<Release> {
        let mut parts = text.split('.').map(|part| part.parse::<u32>().ok().filter(|_| is_plain_number(part)));
        let (Some(Some(major)), Some(Some(minor)), Some(Some(patch)), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        Some(Release { major, minor, patch })
    }
}

/// Digits only, with no leading zero but in `0` itself.
fn is_plain_number(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) && (part == "0" || !part.starts_with('0'))
}

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}
