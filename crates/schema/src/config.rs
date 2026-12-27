//! A repository's `schemas.toml`: which schemas it has, where their
//! generated code goes, its capability registry, and the last release's
//! baseline.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;

/// The name of the file every command reads, in the folder it runs in.
pub const CONFIG_FILE: &str = "schemas.toml";

/// What `yori-schema` generates and checks for one repository. Every path
/// is from the folder `schemas.toml` is in.
#[derive(Debug, Clone)]
pub struct Config {
    /// The folder holding the last release's descriptors and capabilities.
    pub released: PathBuf,
    /// Each crate's schemas, in the order given.
    pub schemas: Vec<SchemaFolder>,
    /// The capability registry and its generated constants.
    pub capabilities: Capabilities,
}

/// One crate's schemas and the folder their generated code goes to.
#[derive(Debug, Clone)]
pub struct SchemaFolder {
    /// The folder of `.proto` files, each named by its path under it.
    pub source: PathBuf,
    /// The folder of generated Rust and `descriptors.binpb`.
    pub generated: PathBuf,
    /// Fully qualified message names whose Debug implementation is supplied by their crate.
    pub redacted_debug: Vec<String>,
    /// Schema import paths to emit as separate Rust files within the package.
    pub separate_files: Vec<String>,
}

/// The capability registry and the Rust file of its constants.
#[derive(Debug, Clone)]
pub struct Capabilities {
    /// The registry, a TOML list.
    pub registry: PathBuf,
    /// The generated Rust file.
    pub generated: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    released: PathBuf,
    #[serde(default)]
    schemas: Vec<SchemaFolderFile>,
    capabilities: CapabilitiesFile,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SchemaFolderFile {
    source: PathBuf,
    generated: PathBuf,
    #[serde(default)]
    redacted_debug: Vec<String>,
    #[serde(default)]
    separate_files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilitiesFile {
    registry: PathBuf,
    generated: PathBuf,
}

impl Config {
    /// Reads `path`, its relative paths taken from its folder.
    pub fn read(path: &Path) -> anyhow::Result<Config> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let file: ConfigFile = toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
        let root = path.parent().unwrap_or(Path::new("."));
        let config = Config::from_file(file, root);
        config.refuse_sources_in_generated().with_context(|| format!("reading {}", path.display()))?;
        Ok(config)
    }

    /// A generated folder holds only generated files, which `generate`
    /// replaces: one that is or holds a schema folder would lose it.
    fn refuse_sources_in_generated(&self) -> anyhow::Result<()> {
        for generated in self.schemas.iter().map(|folder| &folder.generated) {
            if let Some(folder) = self.schemas.iter().find(|folder| folder.source.starts_with(generated)) {
                bail!("generated folder {} is or holds schema folder {}", generated.display(), folder.source.display());
            }
        }
        Ok(())
    }

    fn from_file(file: ConfigFile, root: &Path) -> Config {
        let schemas = file
            .schemas
            .into_iter()
            .map(|folder| SchemaFolder {
                source: root.join(folder.source),
                generated: root.join(folder.generated),
                redacted_debug: folder.redacted_debug,
                separate_files: folder.separate_files,
            })
            .collect();
        Config {
            released: root.join(file.released),
            schemas,
            capabilities: Capabilities {
                registry: root.join(file.capabilities.registry),
                generated: root.join(file.capabilities.generated),
            },
        }
    }
}
