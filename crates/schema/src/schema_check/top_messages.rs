//! Each file's top message, marked `(yori.file) = "<kind>"`: in a file
//! schema's package, the only one of its kind in that package, and its
//! field 1 `repeated string required`, the features a reader must know to
//! read the file. Every other message of a file schema's package is held
//! by one, or is a record of a file's kind (`records.rs`).

use std::collections::HashMap;

use prost_reflect::{DescriptorPool, Kind, MessageDescriptor};

use super::file_types::FileTypes;
use super::package::Package;
use crate::breach::{Breach, Rule};

/// The name field 1 of every top message has.
const REQUIRED_FIELD: &str = "required";

/// Every top message out of place, with no kind, of a kind another of its
/// package has, or whose field 1 isn't `repeated string required`; and
/// every message of a file schema's package that nothing holds and that
/// is neither a top message nor a record.
pub(super) fn check_top_messages(pool: &DescriptorPool, types: &FileTypes) -> Vec<Breach> {
    let mut kinds: HashMap<(String, String), String> = HashMap::new();
    let mut breaches = Vec::new();
    for message in pool.all_messages() {
        let Some(kind) = types.options().file_kind(&message) else {
            if types.options().record_kind(&message).is_none() {
                breaches.extend(unheld(types, &message));
            }
            continue;
        };
        let place = (message.package_name().to_string(), kind.clone());
        if let Some(other) = kinds.insert(place, message.full_name().to_string()) {
            let found = format!("file kind \"{kind}\" is {other}'s too: each kind has one top message in a package");
            breaches.push(Breach::new(Rule::FileTopMessage, message.full_name(), found));
        }
        breaches.extend(misplaced_or_unrequired(&message, &kind));
    }
    breaches
}

/// Whether a message is in a file schema's package, `yori.files.m<major>`.
pub(super) fn holds_files(message: &MessageDescriptor) -> bool {
    Package::parse(message.package_name()).is_some_and(|package| package.holds_files())
}

fn unheld(types: &FileTypes, message: &MessageDescriptor) -> Option<Breach> {
    if !holds_files(message) || types.is_held(message.full_name()) {
        return None;
    }
    let found = "nothing holds it and it isn't a file's top message: mark it (yori.file) or (yori.record), or hold it";
    Some(Breach::new(Rule::FileTopMessage, message.full_name(), found))
}

fn misplaced_or_unrequired(message: &MessageDescriptor, kind: &str) -> Option<Breach> {
    let found = if kind.is_empty() {
        "(yori.file) names no kind of file"
    } else if !holds_files(message) {
        "a file's top message is in a yori.files.m<major> package"
    } else if !has_required_first(message) {
        "field 1 of a file's top message is `repeated string required`"
    } else {
        return None;
    };
    Some(Breach::new(Rule::FileTopMessage, message.full_name(), found))
}

fn has_required_first(message: &MessageDescriptor) -> bool {
    message
        .get_field(1)
        .is_some_and(|field| field.name() == REQUIRED_FIELD && field.is_list() && matches!(field.kind(), Kind::String))
}
