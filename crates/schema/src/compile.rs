//! Compiling a folder of schemas into descriptors, with Yori's options
//! given to every schema.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use prost_reflect::DescriptorPool;
use protox::file::{ChainFileResolver, File, FileResolver, GoogleFileResolver, IncludeFileResolver};

/// The import name of Yori's options, which yori-schema gives every schema.
pub(crate) const OPTIONS_FILE: &str = "yori/options.proto";

const OPTIONS_SOURCE: &str = include_str!("../proto/yori/options.proto");

/// One folder's schemas, compiled.
pub(crate) struct Compiled {
    /// What prost-build generates from: with the schemas' comments, which
    /// become the generated code's doc comments.
    pub for_code: prost_types::FileDescriptorSet,
    /// Every schema and what it imports, with every option and without
    /// comments: what the generated folder keeps and the check reads.
    pub descriptors: Vec<u8>,
}

/// Compiles every `.proto` file under `folder`, each named by its path
/// there.
pub(crate) fn compile(folder: &Path) -> anyhow::Result<Compiled> {
    let names = schema_names(folder)?;
    if names.iter().any(|name| name == OPTIONS_FILE) {
        bail!("{} holds {OPTIONS_FILE}, which is yori-schema's own: remove it", folder.display());
    }
    let mut resolver = ChainFileResolver::new();
    resolver.add(OptionsResolver);
    resolver.add(IncludeFileResolver::new(folder.to_path_buf()));
    resolver.add(GoogleFileResolver::new());
    let mut compiler = protox::Compiler::with_file_resolver(resolver);
    compiler.include_imports(true).include_source_info(true);
    compiler.open_files(&names).with_context(|| format!("compiling the schemas in {}", folder.display()))?;
    let for_code = compiler.file_descriptor_set();
    compiler.include_source_info(false);
    Ok(Compiled { for_code, descriptors: compiler.encode_file_descriptor_set() })
}

/// One pool of every set given, each an encoded `FileDescriptorSet`. A
/// file in more than one set (an import they share) must be the same in
/// each.
pub(crate) fn pool_of(sets: &[&[u8]]) -> anyhow::Result<DescriptorPool> {
    let mut pool = DescriptorPool::new();
    for set in sets {
        pool.decode_file_descriptor_set(*set).context("reading descriptors")?;
    }
    Ok(pool)
}

/// The names of the `.proto` files under `folder`, sorted, so a compile
/// never depends on the order the file system lists them in.
fn schema_names(folder: &Path) -> anyhow::Result<Vec<String>> {
    let mut found = Vec::new();
    collect_schemas(folder, folder, &mut found)?;
    found.sort();
    Ok(found)
}

fn collect_schemas(root: &Path, folder: &Path, found: &mut Vec<String>) -> anyhow::Result<()> {
    let entries = std::fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))?;
    for entry in entries {
        let path: PathBuf = entry.with_context(|| format!("reading {}", folder.display()))?.path();
        if path.is_dir() {
            collect_schemas(root, &path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "proto") {
            found.push(import_name(root, &path)?);
        }
    }
    Ok(())
}

/// A schema's name as an import says it: its path under the folder, with
/// `/` between parts on every system.
fn import_name(root: &Path, path: &Path) -> anyhow::Result<String> {
    let relative =
        path.strip_prefix(root).with_context(|| format!("{} is outside {}", path.display(), root.display()))?;
    let parts: Option<Vec<&str>> = relative.components().map(|part| part.as_os_str().to_str()).collect();
    match parts {
        Some(parts) => Ok(parts.join("/")),
        None => bail!("{} isn't UTF-8", path.display()),
    }
}

/// Gives `yori/options.proto` from the copy built into yori-schema.
struct OptionsResolver;

impl FileResolver for OptionsResolver {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        if name != OPTIONS_FILE {
            return Err(protox::Error::file_not_found(name));
        }
        File::from_source(name, OPTIONS_SOURCE)
    }
}
