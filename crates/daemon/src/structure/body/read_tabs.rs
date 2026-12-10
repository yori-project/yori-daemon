//! A session's tabs as read: those this release shows, each a tree within
//! the bounds with the tabs shown before it, and the rest kept as they
//! were, saying why.

use super::{KeptTabs, NotUnderstoodItems, SessionTabs};
use crate::wire::yori::files::m1::structure_file::{self as body, part_kind};
use std::collections::{HashMap, HashSet};
use yori_proto::structure::check_structure;
use yori_proto::{Axis, Part, Tab, id_address};

/// One session's entry. A tab this release can't show (`unseen` says
/// why) is kept; one the keeping helpers keep whole is only held.
pub(super) fn session(
    read: body::SessionTabs,
    not_understood: &NotUnderstoodItems,
    unseen: &mut Vec<String>,
) -> (u64, SessionTabs) {
    let session = read.session;
    if not_understood.session(session) {
        unseen.push(format!("session {}'s tabs are a later release's", id_address(session)));
        return (session, SessionTabs { shown: Vec::new(), kept: KeptTabs::of_whole(&read.tabs) });
    }
    let mut tabs = SessionTabs::default();
    for mut tab in read.tabs {
        tabs.kept.read(tab.id);
        if not_understood.tab(session, tab.id) {
            tabs.kept.keep_whole(&tab);
            continue;
        }
        let Err(why) = take(&mut tabs.shown, &tab, |part| not_understood.part(session, tab.id, part)) else { continue };
        unseen.push(format!("session {}'s tab {} is kept unseen: {why}", id_address(session), id_address(tab.id)));
        tabs.kept.hold(&tab);
        tab.parts.retain(|part| !not_understood.part(session, tab.id, part.id));
        tabs.kept.keep(tab);
    }
    (session, tabs)
}

/// `tab` shown after `shown`: refused, saying why, when it holds a part
/// this release doesn't understand (`not_understood`), isn't one tree, or
/// takes the tabs past their bounds.
fn take(shown: &mut Vec<Tab>, tab: &body::Tab, not_understood: impl Fn(u64) -> bool) -> Result<(), String> {
    if tab.parts.iter().any(|part| not_understood(part.id)) {
        return Err("it holds a part this release doesn't understand".into());
    }
    shown.push(Tab { id: tab.id, parts: preorder(&tab.parts)? });
    if let Err(why) = check_structure(shown) {
        shown.pop();
        return Err(why);
    }
    Ok(())
}

/// A tab's parts, each split naming its two by id, as the protocol's
/// parts in preorder. Refused unless they are one tree: one root, the
/// part no split names, and every other named once. Walked without
/// recursion, so the bounds refuse a deep tree, never the stack.
fn preorder(parts: &[body::Part]) -> Result<Vec<Part>, String> {
    let by_id: HashMap<u64, &body::Part> = parts.iter().map(|part| (part.id, part)).collect();
    let mut named = HashSet::new();
    for part in parts {
        let Some(part_kind::Kind::Split(split)) = kind(part) else { continue };
        for child in [split.first, split.second] {
            if !named.insert(child) {
                return Err(format!("part {} is in two splits", id_address(child)));
            }
        }
    }
    let mut roots = parts.iter().filter(|part| !named.contains(&part.id));
    let (Some(root), None) = (roots.next(), roots.next()) else {
        return Err("its parts aren't one layout".into());
    };
    let mut flat = Vec::with_capacity(parts.len());
    let mut next = vec![root.id];
    while let Some(id) = next.pop() {
        let part = by_id.get(&id).ok_or_else(|| format!("a split holds part {}, which it lacks", id_address(id)))?;
        let (own, held) = own_part(part)?;
        flat.push(own);
        next.extend(held.map(|(first, second)| [second, first]).into_iter().flatten());
    }
    if flat.len() != parts.len() {
        return Err("some of its parts are in no split of its layout".into());
    }
    Ok(flat)
}

/// A part as the protocol's, and the two parts it splits, if it is a
/// split.
fn own_part(part: &body::Part) -> Result<(Part, Option<(u64, u64)>), String> {
    let id = part.id;
    match kind(part) {
        Some(part_kind::Kind::Pane(pane)) => Ok((Part::Pane { id, terminal: pane.terminal }, None)),
        Some(part_kind::Kind::Split(split)) => {
            let axis = match body::Axis::try_from(split.axis) {
                Ok(body::Axis::Right) => Axis::Right,
                Ok(body::Axis::Down) => Axis::Down,
                _ => return Err(format!("split {} has no axis", id_address(id))),
            };
            let ratio = u16::try_from(split.ratio)
                .map_err(|_| format!("split {}'s ratio {} is past any ratio", id_address(id), split.ratio))?;
            Ok((Part::Split { id, axis, ratio }, Some((split.first, split.second))))
        }
        None => Err(format!("part {} is neither a pane nor a split", id_address(id))),
    }
}

fn kind(part: &body::Part) -> Option<&part_kind::Kind> {
    part.kind.as_ref().and_then(|kind| kind.kind.as_ref())
}
