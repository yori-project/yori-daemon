//! The machine's pins as read: each item at the top that this release
//! shows, a group with its pins, within the bounds with those shown before
//! it, and the rest kept as they were, saying why.

use super::{FilePins, NotUnderstoodItems};
use crate::wire::yori::files::m1::structure_file::{self as body, pinned_kind};
use std::collections::{HashMap, HashSet};
use yori_proto::structure::check_pins;
use yori_proto::{Pin, Pinned, id_address};

/// The pinned items read, in order. A group holding an item this release
/// doesn't understand is kept with its pins, as is a pin in no group it
/// shows.
pub(super) fn pins(read: Vec<body::Pinned>, not_understood: &NotUnderstoodItems, unseen: &mut Vec<String>) -> FilePins {
    let shown = shown(&read, not_understood, unseen);
    let shown_ids: HashSet<u64> = shown.iter().flat_map(ids).collect();
    let at_top: HashSet<u64> = read.iter().filter(|item| item.group == 0).map(|item| item.id).collect();
    let mut pins = FilePins { shown, ..FilePins::default() };
    for item in read {
        pins.kept.read(item.id);
        if shown_ids.contains(&item.id) {
            continue;
        }
        // A pin of a group kept unseen is said and counted with its group.
        let own = of_its_own(&item, &at_top, &shown_ids);
        if own {
            pins.kept.count_unseen();
        }
        if not_understood.pinned(item.id) {
            pins.kept.hold(&item);
            continue;
        }
        if own && item.group != 0 {
            unseen.push(format!("pin {} is kept unseen: it is in no group shown", id_address(item.id)));
        }
        pins.kept.keep(item);
    }
    pins
}

/// Whether `item`, kept, is an item of its own in "Pinned": one at the
/// top, or a pin in no item there (`at_top`) that isn't shown
/// (`shown_ids`), rather than one of a group kept with it.
fn of_its_own(item: &body::Pinned, at_top: &HashSet<u64>, shown_ids: &HashSet<u64>) -> bool {
    item.group == 0 || !at_top.contains(&item.group) || shown_ids.contains(&item.group)
}

/// The items this release shows, each at the top with its group's pins,
/// in order.
fn shown(read: &[body::Pinned], not_understood: &NotUnderstoodItems, unseen: &mut Vec<String>) -> Vec<Pinned> {
    let mut in_group: HashMap<u64, Vec<&body::Pinned>> = HashMap::new();
    for item in read.iter().filter(|item| item.group != 0) {
        in_group.entry(item.group).or_default().push(item);
    }
    let mut shown = Vec::new();
    for item in read.iter().filter(|item| item.group == 0 && !not_understood.pinned(item.id)) {
        let in_it = in_group.get(&item.id).map(Vec::as_slice).unwrap_or_default();
        if let Err(why) = take(&mut shown, item, in_it, not_understood) {
            unseen.push(format!("pinned item {} is kept unseen: {why}", id_address(item.id)));
        }
    }
    shown
}

/// `item`, with `in_it` if it is a group, shown after `shown`: refused,
/// saying why, when a group holds anything but folders this release
/// understands, or it takes the pins past their bounds.
fn take(
    shown: &mut Vec<Pinned>,
    item: &body::Pinned,
    in_it: &[&body::Pinned],
    not_understood: &NotUnderstoodItems,
) -> Result<(), String> {
    let own = match kind(item) {
        Some(pinned_kind::Kind::Folder(folder)) => Pinned::Pin(pin(item.id, folder)),
        Some(pinned_kind::Kind::Group(group)) => {
            let pins = in_it.iter().map(|pin| folder_in_group(pin, not_understood)).collect::<Result<_, _>>()?;
            Pinned::Group { id: item.id, name: group.name.clone(), pins }
        }
        None => return Err("it is neither a folder nor a group".into()),
    };
    shown.push(own);
    if let Err(why) = check_pins(shown) {
        shown.pop();
        return Err(why);
    }
    Ok(())
}

fn folder_in_group(pin: &body::Pinned, not_understood: &NotUnderstoodItems) -> Result<Pin, String> {
    match kind(pin) {
        Some(pinned_kind::Kind::Folder(folder)) if !not_understood.pinned(pin.id) => Ok(self::pin(pin.id, folder)),
        _ => Err(format!("it holds {}, which isn't a folder this release understands", id_address(pin.id))),
    }
}

fn pin(id: u64, folder: &body::Folder) -> Pin {
    Pin { id, path: super::schema().utf8_of::<body::Folder>("path", folder.path.clone()) }
}

fn kind(item: &body::Pinned) -> Option<&pinned_kind::Kind> {
    item.kind.as_ref().and_then(|kind| kind.kind.as_ref())
}

/// The ids an item shown holds: its own, and its pins' if it is a group.
fn ids(item: &Pinned) -> Vec<u64> {
    match item {
        Pinned::Pin(pin) => vec![pin.id],
        Pinned::Group { id, pins, .. } => std::iter::once(*id).chain(pins.iter().map(|pin| pin.id)).collect(),
    }
}
