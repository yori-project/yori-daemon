//! The generated files: each schema folder's Rust (prost-build) and
//! descriptors, and the capability registry's constants. Written by
//! `yori-schema generate`; `yori-schema check` makes them again in a
//! scratch folder and refuses any difference from what is checked in.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, bail};

use crate::breach::{Breach, Rule};
use crate::capabilities::constants;
use crate::capabilities::registry::Registry;
use crate::compile::Compiled;
use crate::config::{Config, SchemaFolder};

/// The descriptors of a folder's schemas, beside its generated code.
pub(crate) const DESCRIPTORS_FILE: &str = "descriptors.binpb";

/// The generated module that includes each package's code.
const MODULE_FILE: &str = "mod.rs";

/// Writes every generated file. A generated folder holds only what is
/// generated: a file the schemas no longer make is removed.
pub(crate) fn write_generated(config: &Config, compiled: &[Compiled]) -> anyhow::Result<()> {
    for (folder, schemas) in config.schemas.iter().zip(compiled) {
        let scratch = generate_in_scratch(schemas, folder)?;
        replace_folder(scratch.path(), &folder.generated)?;
    }
    let constants = constants::render(&Registry::read(&config.capabilities.registry)?)?;
    write_file(&config.capabilities.generated, constants.as_bytes())
}

/// A breach for each generated file that isn't what the schemas and the
/// registry make now: different, missing, or no longer made.
pub(crate) fn stale_generated(config: &Config, compiled: &[Compiled]) -> anyhow::Result<Vec<Breach>> {
    let mut breaches = Vec::new();
    for (folder, schemas) in config.schemas.iter().zip(compiled) {
        let scratch = generate_in_scratch(schemas, folder)?;
        breaches.extend(folder_differences(scratch.path(), folder)?);
    }
    let constants = constants::render(&Registry::read(&config.capabilities.registry)?)?;
    let path = &config.capabilities.generated;
    if read_if_there(path)?.as_deref() != Some(constants.as_bytes()) {
        breaches.push(stale(path, "isn't what the capability registry makes"));
    }
    Ok(breaches)
}

/// The Rust prost-build writes for a folder's schemas, with its module
/// file, and their descriptors, in a scratch folder removed when dropped.
/// Every message is given its full name (`prost::Name`), by which code
/// finds its descriptor among the folder's.
fn generate_in_scratch(schemas: &Compiled, folder: &SchemaFolder) -> anyhow::Result<tempfile::TempDir> {
    let scratch = tempfile::tempdir().context("making a scratch folder")?;
    prost_build::Config::new()
        .out_dir(scratch.path())
        .include_file(MODULE_FILE)
        .enable_type_names()
        .skip_debug(&folder.redacted_debug)
        .compile_fds(schemas.for_code.clone())
        .context("generating Rust from the schemas")?;
    write_file(&scratch.path().join(DESCRIPTORS_FILE), &schemas.descriptors)?;
    Ok(scratch)
}

fn folder_differences(made: &Path, folder: &SchemaFolder) -> anyhow::Result<Vec<Breach>> {
    let kept = &folder.generated;
    let mut names = file_names(made)?;
    names.extend(file_names(kept)?);
    let mut breaches = Vec::new();
    for name in names {
        let found = match (read_if_there(&made.join(&name))?, read_if_there(&kept.join(&name))?) {
            (Some(made), Some(kept)) if made == kept => continue,
            (Some(_), Some(_)) => "isn't what its schemas make",
            (Some(_), None) => "is missing",
            (None, _) => "is no longer made by any schema",
        };
        breaches.push(stale(&kept.join(&name), found));
    }
    Ok(breaches)
}

fn stale(path: &Path, found: &str) -> Breach {
    Breach::new(Rule::GeneratedCode, path.display().to_string(), format!("{found}: run `yori-schema generate`"))
}

/// The names of the files in `folder`, none if it doesn't exist. A
/// subfolder is refused: a generated folder holds generated files alone.
fn file_names(folder: &Path) -> anyhow::Result<BTreeSet<String>> {
    if !folder.exists() {
        return Ok(BTreeSet::new());
    }
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))? {
        let entry = entry.with_context(|| format!("reading {}", folder.display()))?;
        let path = entry.path();
        if path.is_dir() {
            bail!(
                "{} holds a folder, {}: a generated folder holds generated files alone",
                folder.display(),
                path.display()
            );
        }
        names.insert(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

/// Makes `folder` hold exactly the files of `made`.
fn replace_folder(made: &Path, folder: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(folder).with_context(|| format!("making {}", folder.display()))?;
    let made_names = file_names(made)?;
    for name in file_names(folder)?.difference(&made_names) {
        let path = folder.join(name);
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
    }
    for name in &made_names {
        let bytes = std::fs::read(made.join(name)).with_context(|| format!("reading the generated {name}"))?;
        write_file(&folder.join(name), &bytes)?;
    }
    Ok(())
}

/// A file's bytes, or none if there is no such file.
fn read_if_there(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
}
