//! The baseline: the last release's schemas and capabilities, which every
//! later change is compared with. Written at each release.

use std::path::Path;

use anyhow::Context;
use prost_reflect::DescriptorPool;

use crate::capabilities::registry::Registry;
use crate::compile::{Compiled, pool_of};
use crate::config::Config;
use crate::generate::DESCRIPTORS_FILE;

/// The last release's capability registry, as it was.
const CAPABILITIES_FILE: &str = "capabilities.toml";

/// The last release's schemas and capability registry.
pub(crate) struct Baseline {
    pub schemas: DescriptorPool,
    pub capabilities: Registry,
}

/// Reads the baseline in `folder`.
pub(crate) fn read_baseline(folder: &Path) -> anyhow::Result<Baseline> {
    let path = folder.join(DESCRIPTORS_FILE);
    let descriptors = std::fs::read(&path).with_context(|| format!("reading the baseline {}", path.display()))?;
    let schemas = pool_of(&[&descriptors]).with_context(|| format!("reading the baseline {}", path.display()))?;
    let capabilities = Registry::read(&folder.join(CAPABILITIES_FILE))?;
    Ok(Baseline { schemas, capabilities })
}

/// Makes the schemas and the registry as they are now the baseline: every
/// schema's descriptors in one set, and the registry copied as it is.
pub(crate) fn write_baseline(config: &Config, compiled: &[Compiled]) -> anyhow::Result<()> {
    let sets: Vec<&[u8]> = compiled.iter().map(|schemas| schemas.descriptors.as_slice()).collect();
    let descriptors = pool_of(&sets)?.encode_to_vec();
    let folder = &config.released;
    std::fs::create_dir_all(folder).with_context(|| format!("making {}", folder.display()))?;
    let path = folder.join(DESCRIPTORS_FILE);
    std::fs::write(&path, descriptors).with_context(|| format!("writing {}", path.display()))?;
    let registry = &config.capabilities.registry;
    Registry::read(registry)?;
    let copy = folder.join(CAPABILITIES_FILE);
    std::fs::copy(registry, &copy).with_context(|| format!("copying {} to {}", registry.display(), copy.display()))?;
    Ok(())
}
