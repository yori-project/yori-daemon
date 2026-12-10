//! This machine's pins and groups: a `PinEdit` applied to them, a group
//! left with one pin undone, and refusals that name the pin by its path.

use super::Gone;
use super::body::KeptPins;
use anyhow::{Result, anyhow, bail};
use yori_proto::structure::{self, check_group_name, check_pins};
use yori_proto::{Pin, PinEdit, Pinned, id_address};

/// Where a pin or group is among a machine's pins: at the top, or in the
/// group at that place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Top(usize),
    InGroup(usize, usize),
}

fn find(pinned: &[Pinned], id: u64) -> Option<At> {
    for (i, item) in pinned.iter().enumerate() {
        if item.id() == id {
            return Some(At::Top(i));
        }
        if let Pinned::Group { pins, .. } = item
            && let Some(j) = pins.iter().position(|p| p.id == id)
        {
            return Some(At::InGroup(i, j));
        }
    }
    None
}

fn all_ids(pinned: &[Pinned]) -> impl Iterator<Item = u64> + '_ {
    pinned.iter().flat_map(|item| {
        let inner: Vec<u64> = match item {
            Pinned::Pin(_) => Vec::new(),
            Pinned::Group { pins, .. } => pins.iter().map(|p| p.id).collect(),
        };
        std::iter::once(item.id()).chain(inner)
    })
}

/// A group left with one pin is undone: that pin takes its place.
fn undo_lone_group(pinned: &mut [Pinned], at: usize, gone_now: &mut Vec<(u64, &'static str, String)>, by: &str) {
    if let Pinned::Group { id, pins, .. } = &pinned[at]
        && pins.len() == 1
    {
        gone_now.push((*id, "group", format!("was undone on {by}: one pin was left in it")));
        let only = pins[0].clone();
        pinned[at] = Pinned::Pin(only);
    }
}

/// The place where pins are, in refusals.
const PINS: &str = "this machine's pins";

/// Apply `edit` (a `PinEdit::Pin`'s path already resolved by the daemon:
/// absolute, symlinks followed) to a machine's `pinned`: what it leaves, or
/// why it is refused (and nothing changes). No id or path an item `kept`
/// unseen holds is taken.
pub fn edit_pins(pinned: &[Pinned], kept: &KeptPins, gone: &mut Gone, edit: &PinEdit, on: &str) -> Result<Vec<Pinned>> {
    let mut now = pinned.to_vec();
    let mut went = Vec::new();
    let missing = |kind: &str, id: u64| gone.missing(kind, id, PINS);
    let top = |now: &[Pinned], id: u64| now.iter().position(|p| p.id() == id);
    // Where a pin or group goes before `b` at the top: refused, saying
    // why, if `b` is in a group, or gone.
    let before_at_top = |now: &[Pinned], b: u64| match find(now, b) {
        Some(At::Top(i)) => Ok(i),
        Some(At::InGroup(i, _)) => {
            let Pinned::Group { name, .. } = &now[i] else { unreachable!("found in a group") };
            Err(anyhow!("{} is in group {name}: this goes at the top, before a pin or a group there", pin_path(now, b)))
        }
        None => Err(missing("pin", b)),
    };
    match edit {
        PinEdit::Pin { pin, path, before } => {
            if *pin == 0 || all_ids(&now).any(|i| i == *pin) || kept.holds(*pin) {
                bail!("the id {} is taken: choose another", id_address(*pin));
            }
            if now.iter().flat_map(pins_of).any(|p| p.path == *path) || kept.pins(path) {
                bail!("{path} is pinned already");
            }
            let at = match before {
                Some(b) => before_at_top(&now, *b)?,
                None => now.len(),
            };
            now.insert(at, Pinned::Pin(Pin { id: *pin, path: path.clone() }));
        }
        PinEdit::Unpin { item } => match find(&now, *item).ok_or_else(|| missing("pin", *item))? {
            At::Top(i) => {
                let removed = now.remove(i);
                let kind = if matches!(removed, Pinned::Group { .. }) { "group" } else { "pin" };
                went.push((*item, kind, format!("was unpinned on {on}")));
                if let Pinned::Group { pins, .. } = removed {
                    for p in pins {
                        went.push((p.id, "pin", format!("was unpinned with its group on {on}")));
                    }
                }
            }
            At::InGroup(i, j) => {
                if let Pinned::Group { pins, .. } = &mut now[i] {
                    pins.remove(j);
                }
                went.push((*item, "pin", format!("was unpinned on {on}")));
                undo_lone_group(&mut now, i, &mut went, on);
            }
        },
        PinEdit::Group { pin, onto, group } => {
            if pin == onto {
                bail!("a pin can't be grouped with itself");
            }
            let from = find(&now, *pin).ok_or_else(|| missing("pin", *pin))?;
            let target = find(&now, *onto).ok_or_else(|| missing("pin", *onto))?;
            let moving = match from {
                At::Top(i) => match &now[i] {
                    Pinned::Pin(p) => p.clone(),
                    Pinned::Group { .. } => bail!("a group can't go into another: drag its pins one by one"),
                },
                At::InGroup(i, j) => match &now[i] {
                    Pinned::Group { pins, .. } => pins[j].clone(),
                    Pinned::Pin(_) => unreachable!("found in a group"),
                },
            };
            // The group it joins, by id, and whether it is made now.
            let (into, made) = match target {
                At::Top(i) => match &now[i] {
                    Pinned::Group { id, .. } => (*id, false),
                    Pinned::Pin(_) => {
                        if *group == 0 || all_ids(&now).any(|i| i == *group) || kept.holds(*group) {
                            bail!("the id {} is taken: choose another", id_address(*group));
                        }
                        (*group, true)
                    }
                },
                At::InGroup(i, _) => (now[i].id(), false),
            };
            if matches!(from, At::InGroup(i, _) if now[i].id() == into) {
                // Already in that group: nothing changes.
                return Ok(now);
            }
            // Out of where it was; a group that leaves with one pin is
            // undone below, once the pin is in its new place.
            match from {
                At::Top(i) => {
                    now.remove(i);
                }
                At::InGroup(i, j) => {
                    if let Pinned::Group { pins, .. } = &mut now[i] {
                        pins.remove(j);
                    }
                }
            }
            if made {
                let at = top(&now, *onto).expect("still at the top");
                let Pinned::Pin(target) = now[at].clone() else { unreachable!("a pin at the top") };
                now[at] = Pinned::Group { id: into, name: structure::GROUP_NAME.into(), pins: vec![target, moving] };
            } else {
                let at = top(&now, into).expect("the group is at the top");
                if let Pinned::Group { pins, .. } = &mut now[at] {
                    pins.push(moving);
                }
            }
            // The group it left, if one pin is left in it (one made or joined
            // has at least two).
            for i in 0..now.len() {
                undo_lone_group(&mut now, i, &mut went, on);
            }
        }
        PinEdit::Ungroup { pin, before } => {
            let At::InGroup(i, j) = find(&now, *pin).ok_or_else(|| missing("pin", *pin))? else {
                bail!("{} isn't in a group", pin_path(&now, *pin));
            };
            if let Some(b) = before
                && *b != *pin
            {
                before_at_top(&now, *b)?;
            }
            let moving = match &mut now[i] {
                Pinned::Group { pins, .. } => pins.remove(j),
                Pinned::Pin(_) => unreachable!("found in a group"),
            };
            undo_lone_group(&mut now, i, &mut went, on);
            let at = match before {
                Some(b) => top(&now, *b).unwrap_or(now.len()),
                None => now.len(),
            };
            now.insert(at, Pinned::Pin(moving));
        }
        PinEdit::Rename { group, name } => {
            check_group_name(name).map_err(|e| anyhow!("{e}"))?;
            match top(&now, *group).map(|i| &mut now[i]) {
                Some(Pinned::Group { name: n, .. }) => *n = name.clone(),
                Some(Pinned::Pin(p)) => bail!("{} is a pin, not a group", p.path),
                None => return Err(missing("group", *group)),
            }
        }
        PinEdit::Move { item, before } => match find(&now, *item).ok_or_else(|| missing("pin", *item))? {
            At::Top(i) => {
                if *before != Some(*item) {
                    if let Some(b) = before {
                        match find(&now, *b) {
                            Some(At::Top(_)) => {}
                            Some(At::InGroup(..)) => bail!("it goes into a group by dragging it onto one"),
                            None => return Err(missing("pin", *b)),
                        }
                    }
                    let moving = now.remove(i);
                    let to = match before {
                        Some(b) => top(&now, *b).unwrap_or(now.len()),
                        None => now.len(),
                    };
                    now.insert(to, moving);
                }
            }
            At::InGroup(i, j) => {
                if *before != Some(*item) {
                    let Pinned::Group { pins, .. } = &mut now[i] else { unreachable!("found in a group") };
                    if let Some(b) = before
                        && !pins.iter().any(|p| p.id == *b)
                    {
                        bail!("a pin moves within its own group: drag it out of the group first");
                    }
                    let moving = pins.remove(j);
                    let to = match before {
                        Some(b) => pins.iter().position(|p| p.id == *b).unwrap_or(pins.len()),
                        None => pins.len(),
                    };
                    pins.insert(to, moving);
                }
            }
        },
    }
    check_pins(&now).map_err(|e| anyhow!("{e}"))?;
    for (id, kind, how) in went {
        gone.note(id, kind, how);
    }
    Ok(now)
}

fn pins_of(item: &Pinned) -> Vec<&Pin> {
    match item {
        Pinned::Pin(p) => vec![p],
        Pinned::Group { pins, .. } => pins.iter().collect(),
    }
}

fn pin_path(pinned: &[Pinned], id: u64) -> String {
    pinned.iter().flat_map(pins_of).find(|p| p.id == id).map_or_else(|| id_address(id), |p| p.path.clone())
}
