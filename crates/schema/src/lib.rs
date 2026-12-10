//! `yori-schema`: Yori's Protocol Buffers tooling, for every repository
//! whose crates speak a Yori protocol. From a repository's
//! `schemas.toml`, it generates each crate's Rust and descriptors from its
//! schemas (protox, prost-build) and the constants of its capability
//! registry, and checks every change against the last release's baseline:
//! within a protocol major, only additions. It writes that baseline at
//! each release. It owns `yori/options.proto`, which it gives every
//! schema.
//!
//! It owns no schema and no protocol: each repository keeps its own, and
//! the crates that speak one depend on prost and prost-reflect, never on
//! this.

mod baseline;
mod breach;
mod capabilities;
mod compile;
mod config;
mod generate;
mod schema_check;

pub use breach::{Breach, Rule};
pub use config::{CONFIG_FILE, Capabilities, Config, SchemaFolder};

use anyhow::bail;
use compile::{Compiled, compile, pool_of};

/// Writes each folder's generated Rust and descriptors, and the
/// capability constants.
pub fn generate(config: &Config) -> anyhow::Result<()> {
    generate::write_generated(config, &compile_all(config)?)
}

/// Every breach: generated files that aren't what their sources make, and
/// every change to a schema or the capability registry, since the
/// baseline, that isn't an addition within its major.
pub fn check(config: &Config) -> anyhow::Result<Vec<Breach>> {
    let compiled = compile_all(config)?;
    let mut breaches = generate::stale_generated(config, &compiled)?;
    let released = baseline::read_baseline(&config.released)?;
    let sets: Vec<&[u8]> = compiled.iter().map(|schemas| schemas.descriptors.as_slice()).collect();
    let current_schemas = pool_of(&sets)?;
    breaches.extend(schema_check::check_schemas(&released.schemas, &current_schemas));
    let current = capabilities::registry::Registry::read(&config.capabilities.registry)?;
    let dropped = schema_check::protocols_that_dropped_a_major(&released.schemas, &current_schemas);
    breaches.extend(capabilities::removal::removed_capabilities(&released.capabilities, &current, &dropped));
    Ok(breaches)
}

/// Makes the schemas and the capability registry as they are now the
/// baseline every later change is compared with: run at each release.
/// Refused, writing nothing, unless [`check`] passes against the baseline
/// it replaces, so no change it would refuse becomes the baseline.
pub fn write_baseline(config: &Config) -> anyhow::Result<()> {
    let breaches = check(config)?;
    if !breaches.is_empty() {
        let lines: Vec<String> = breaches.iter().map(Breach::to_string).collect();
        bail!("the baseline is written only once `yori-schema check` passes; it refuses:\n{}", lines.join("\n"));
    }
    baseline::write_baseline(config, &compile_all(config)?)
}

fn compile_all(config: &Config) -> anyhow::Result<Vec<Compiled>> {
    config.schemas.iter().map(|folder| compile(&folder.source)).collect()
}
