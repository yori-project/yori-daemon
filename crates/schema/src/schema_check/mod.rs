//! The schema check: every schema compared with the last release's, and
//! held to the rules that keep each change an addition within its
//! protocol major.

mod compare;
mod every_schema;
mod file_rules;
mod file_types;
mod keys;
mod option_changes;
mod options;
pub(crate) mod package;
mod records;
mod reserved;
#[cfg(test)]
mod tests;
mod texts;
mod top_messages;

use std::collections::{BTreeMap, BTreeSet};

use package::Package;
use prost_reflect::{DescriptorPool, FileDescriptor};

use crate::breach::Breach;
use crate::compile::OPTIONS_FILE;

/// Every breach of the rules by `current`, compared with `released`, the
/// last release's schemas.
pub(crate) fn check_schemas(released: &DescriptorPool, current: &DescriptorPool) -> Vec<Breach> {
    let mut breaches = every_schema::check_every_schema(current);
    breaches.extend(keys::check_keys(current));
    breaches.extend(compare::compare(released, current));
    breaches.extend(file_rules::check_file_rules(released, current));
    breaches
}

/// A pool's schemas: every file but Yori's options and the well-known
/// types they import, which are nobody's schema.
fn schemas(pool: &DescriptorPool) -> impl Iterator<Item = FileDescriptor> + '_ {
    pool.files().filter(is_schema)
}

fn is_schema(file: &FileDescriptor) -> bool {
    file.name() != OPTIONS_FILE && !file.name().starts_with("google/protobuf/")
}

/// The protocols that dropped a major: `released` had two of its majors,
/// and `current` no longer holds the earlier. Only then may the
/// capabilities that only the earlier major needed go.
pub(crate) fn protocols_that_dropped_a_major(released: &DescriptorPool, current: &DescriptorPool) -> BTreeSet<String> {
    let still = majors(current);
    let dropped = |(protocol, majors): &(String, BTreeSet<u32>)| {
        let earliest = majors.first().copied();
        majors.len() > 1 && !still.get(protocol).is_some_and(|now| earliest.is_some_and(|major| now.contains(&major)))
    };
    majors(released).into_iter().filter(dropped).map(|(protocol, _)| protocol).collect()
}

fn majors(pool: &DescriptorPool) -> BTreeMap<String, BTreeSet<u32>> {
    let mut majors: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    for package in schemas(pool).filter_map(|file| Package::parse(file.package_name())) {
        majors.entry(package.protocol).or_default().insert(package.major);
    }
    majors
}
