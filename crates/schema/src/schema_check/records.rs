//! Each record, a message marked `(yori.record) = "<kind>"`: written on its
//! own inside a file of that kind, after the file's top message (a history
//! file's entries, appended one by one), so nothing holds it. It is in a
//! file schema's package, and its kind is one a top message there has.

use std::collections::HashSet;

use prost_reflect::{DescriptorPool, MessageDescriptor};

use super::file_types::FileTypes;
use super::top_messages::holds_files;
use crate::breach::{Breach, Rule};

/// Every record with no kind, that is a top message too, outside a file
/// schema's package, or of a kind no top message of its package has.
pub(super) fn check_records(pool: &DescriptorPool, types: &FileTypes) -> Vec<Breach> {
    let kinds: HashSet<(String, String)> = pool
        .all_messages()
        .filter_map(|message| {
            types.options().file_kind(&message).map(|kind| (message.package_name().to_string(), kind))
        })
        .collect();
    pool.all_messages().filter_map(|message| record_breach(types, &kinds, &message)).collect()
}

fn record_breach(types: &FileTypes, kinds: &HashSet<(String, String)>, message: &MessageDescriptor) -> Option<Breach> {
    let kind = types.options().record_kind(message)?;
    let found = if kind.is_empty() {
        "(yori.record) names no kind of file".to_string()
    } else if types.options().file_kind(message).is_some() {
        "a record is no file's top message: (yori.file) and (yori.record) both mark it".to_string()
    } else if !holds_files(message) {
        "a record is in a yori.files.m<major> package".to_string()
    } else if !kinds.contains(&(message.package_name().to_string(), kind.clone())) {
        format!("(yori.record) names \"{kind}\", which no top message of its package is")
    } else {
        return None;
    };
    Some(Breach::new(Rule::FileRecord, message.full_name(), found))
}
