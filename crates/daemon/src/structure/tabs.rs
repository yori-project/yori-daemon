//! A session's tabs and splits as trees: an `Arrange` edit applied to them,
//! checked whole, and the panes whose terminal is gone pruned.

use super::{Editing, Gone};
use anyhow::{Result, anyhow, bail};
use yori_proto::structure::{self, Node, RATIO_EVEN, RATIO_WHOLE, check_structure};
use yori_proto::{Arrange, Part, Tab, id_address};

/// One tab as a tree.
struct Tree {
    id: u64,
    root: Node,
}

/// `tabs` as trees. They are valid (every structure kept was checked).
fn trees(tabs: &[Tab]) -> Result<Vec<Tree>> {
    tabs.iter().map(|t| Ok(Tree { id: t.id, root: structure::tree(&t.parts).map_err(|e| anyhow!("{e}"))? })).collect()
}

fn flat(trees: Vec<Tree>) -> Vec<Tab> {
    trees.into_iter().map(|t| Tab { id: t.id, parts: t.root.parts() }).collect()
}

/// Every id in `tabs` (tabs, panes, splits).
fn ids(tabs: &[Tab]) -> impl Iterator<Item = u64> + '_ {
    tabs.iter().flat_map(|t| {
        std::iter::once(t.id).chain(t.parts.iter().map(|p| match *p {
            Part::Pane { id, .. } | Part::Split { id, .. } => id,
        }))
    })
}

/// The terminals `tabs` show.
fn shown(tabs: &[Tab]) -> impl Iterator<Item = u64> + '_ {
    tabs.iter().flat_map(|t| &t.parts).filter_map(|p| match *p {
        Part::Pane { terminal, .. } => Some(terminal),
        Part::Split { .. } => None,
    })
}

/// Refused unless every one of `new` is an id nothing in `tabs`, nor in
/// the session's tabs kept unseen, has, and not 0.
fn fresh(tabs: &[Tab], by: &Editing<'_>, new: &[u64]) -> Result<()> {
    for (i, id) in new.iter().enumerate() {
        if *id == 0 || new[..i].contains(id) || ids(tabs).any(|t| t == *id) || by.kept.holds(*id) {
            bail!("the id {} is taken: choose another", id_address(*id));
        }
    }
    Ok(())
}

/// Refused if `tabs`, a session's first, take an id or a terminal one of
/// its tabs kept unseen holds.
fn clear_of_kept(tabs: &[Tab], by: &Editing<'_>) -> Result<()> {
    fresh(&[], by, &ids(tabs).collect::<Vec<u64>>())?;
    shown(tabs).try_for_each(|t| not_in_a_pane(&[], by, t, &by.terminal(t)?))
}

/// Refused if `terminal`, at `address`, is in a pane of `tabs` or of one
/// of the session's tabs kept unseen.
fn not_in_a_pane(tabs: &[Tab], by: &Editing<'_>, terminal: u64, address: &str) -> Result<()> {
    if shown(tabs).any(|t| t == terminal) {
        bail!("{address} is in a pane already");
    }
    if by.kept.shows(terminal) {
        bail!("{address} is in a pane of a later release's tab, kept as it is");
    }
    Ok(())
}

/// The pane `pane` in `node`, as a mutable place.
fn pane_mut(node: &mut Node, pane: u64) -> Option<&mut Node> {
    match node {
        Node::Pane { id, .. } if *id == pane => Some(node),
        Node::Pane { .. } => None,
        Node::Split { first, second, .. } => {
            // Two looks rather than one `or_else`, which would borrow twice.
            if contains_pane(first, pane) { pane_mut(first, pane) } else { pane_mut(second, pane) }
        }
    }
}

fn contains_pane(node: &Node, pane: u64) -> bool {
    match node {
        Node::Pane { id, .. } => *id == pane,
        Node::Split { first, second, .. } => contains_pane(first, pane) || contains_pane(second, pane),
    }
}

fn split_mut(node: &mut Node, split: u64) -> Option<&mut Node> {
    match node {
        Node::Pane { .. } => None,
        Node::Split { id, .. } if *id == split => Some(node),
        Node::Split { first, second, .. } => {
            if contains_split(first, split) {
                split_mut(first, split)
            } else {
                split_mut(second, split)
            }
        }
    }
}

fn contains_split(node: &Node, split: u64) -> bool {
    match node {
        Node::Pane { .. } => false,
        Node::Split { id, first, second, .. } => {
            *id == split || contains_split(first, split) || contains_split(second, split)
        }
    }
}

/// `node` without pane `pane`: its sibling takes the split's place, and
/// the split that held it is returned too. `None` if `node` was that pane.
fn without(node: Node, pane: u64, splits: &mut Vec<u64>) -> Option<Node> {
    match node {
        Node::Pane { id, .. } if id == pane => None,
        Node::Pane { .. } => Some(node),
        Node::Split { id, axis, ratio, first, second } => {
            match (without(*first, pane, splits), without(*second, pane, splits)) {
                (None, rest) | (rest, None) => {
                    splits.push(id);
                    rest
                }
                (Some(first), Some(second)) => {
                    Some(Node::Split { id, axis, ratio, first: Box::new(first), second: Box::new(second) })
                }
            }
        }
    }
}

/// The tab whose layout has pane `pane`, by its place among `trees`.
fn tab_of_pane(trees: &[Tree], pane: u64) -> Option<usize> {
    trees.iter().position(|t| contains_pane(&t.root, pane))
}

/// Apply `edit` to a session's `tabs`: the tabs it leaves, or why it is
/// refused (and nothing changes). What it closes is noted in `gone`, only
/// once the result is known to be within bounds.
pub fn arrange(tabs: &[Tab], gone: &mut Gone, edit: &Arrange, by: &Editing<'_>) -> Result<Vec<Tab>> {
    let mut trees = trees(tabs)?;
    let mut went: Vec<(u64, &'static str, String)> = Vec::new();
    let missing = |kind: &str, id: u64| gone.missing(kind, id, by.session);
    match edit {
        Arrange::Begin { tabs: new } => {
            if !tabs.is_empty() {
                bail!("{} has its tabs already: it keeps those", by.session);
            }
            if new.is_empty() {
                bail!("no tabs were given");
            }
            for t in shown(new) {
                by.terminal(t)?;
            }
            trees = self::trees_checked(new)?;
            clear_of_kept(new, by)?;
        }
        Arrange::AddTab { tab, pane, terminal, before } => {
            fresh(tabs, by, &[*tab, *pane])?;
            not_in_a_pane(tabs, by, *terminal, &by.terminal(*terminal)?)?;
            let at = match before {
                Some(b) => trees.iter().position(|t| t.id == *b).ok_or_else(|| missing("tab", *b))?,
                None => trees.len(),
            };
            trees.insert(at, Tree { id: *tab, root: Node::Pane { id: *pane, terminal: *terminal } });
        }
        Arrange::CloseTab { tab } => {
            let at = trees.iter().position(|t| t.id == *tab).ok_or_else(|| missing("tab", *tab))?;
            let closed = trees.remove(at);
            went.push((closed.id, "tab", format!("was closed on {}", by.on)));
            for part in closed.root.parts() {
                match part {
                    Part::Pane { id, .. } => went.push((id, "pane", format!("was closed with its tab on {}", by.on))),
                    Part::Split { id, .. } => went.push((id, "split", format!("was closed with its tab on {}", by.on))),
                }
            }
        }
        Arrange::MoveTab { tab, before } => {
            let from = trees.iter().position(|t| t.id == *tab).ok_or_else(|| missing("tab", *tab))?;
            if *before != Some(*tab) {
                if let Some(b) = before
                    && !trees.iter().any(|t| t.id == *b)
                {
                    return Err(missing("tab", *b));
                }
                let moving = trees.remove(from);
                let to = match before {
                    Some(b) => trees.iter().position(|t| t.id == *b).unwrap_or(trees.len()),
                    None => trees.len(),
                };
                trees.insert(to, moving);
            }
        }
        Arrange::Split { pane, axis, split, new, terminal } => {
            let at = tab_of_pane(&trees, *pane).ok_or_else(|| missing("pane", *pane))?;
            fresh(tabs, by, &[*split, *new])?;
            not_in_a_pane(tabs, by, *terminal, &by.terminal(*terminal)?)?;
            let place = pane_mut(&mut trees[at].root, *pane).expect("its tab has it");
            let old = std::mem::replace(place, Node::Pane { id: 0, terminal: 0 });
            *place = Node::Split {
                id: *split,
                axis: *axis,
                ratio: RATIO_EVEN,
                first: Box::new(old),
                second: Box::new(Node::Pane { id: *new, terminal: *terminal }),
            };
        }
        Arrange::ClosePane { pane } => {
            let at = tab_of_pane(&trees, *pane).ok_or_else(|| missing("pane", *pane))?;
            let tab = trees.remove(at);
            let mut splits = Vec::new();
            went.push((*pane, "pane", format!("was closed on {}", by.on)));
            match without(tab.root, *pane, &mut splits) {
                Some(root) => trees.insert(at, Tree { id: tab.id, root }),
                None => went.push((tab.id, "tab", format!("was closed with its last pane on {}", by.on))),
            }
            for s in splits {
                went.push((s, "split", format!("was undone when a pane in it was closed on {}", by.on)));
            }
        }
        Arrange::SetRatio { split, ratio } => {
            if *ratio == 0 || *ratio >= RATIO_WHOLE {
                bail!("a split's ratio is between 1 and {}, not {ratio}", RATIO_WHOLE - 1);
            }
            let found = trees.iter_mut().find_map(|t| split_mut(&mut t.root, *split));
            let Some(Node::Split { ratio: r, .. }) = found else { return Err(missing("split", *split)) };
            *r = *ratio;
        }
        Arrange::Show { pane, terminal } => {
            let at = tab_of_pane(&trees, *pane).ok_or_else(|| missing("pane", *pane))?;
            let address = by.terminal(*terminal)?;
            let place = pane_mut(&mut trees[at].root, *pane).expect("its tab has it");
            let Node::Pane { terminal: showing, .. } = place else { unreachable!("a pane is found as a pane") };
            if *showing != *terminal {
                not_in_a_pane(tabs, by, *terminal, &address)?;
                *showing = *terminal;
            }
        }
    }
    let result = flat(trees);
    check_structure(&result).map_err(|e| anyhow!("{e}"))?;
    for (id, kind, how) in went {
        gone.note(id, kind, how);
    }
    Ok(result)
}

/// `tabs` checked whole, as trees.
fn trees_checked(tabs: &[Tab]) -> Result<Vec<Tree>> {
    check_structure(tabs).map_err(|e| anyhow!("{e}"))?;
    trees(tabs)
}

/// `tabs` without the panes whose terminal `keep` says is gone: each goes
/// from its tab (a tab left with none goes too), noted in `gone` with why
/// (`why` of its terminal: `its terminal api/3 was removed`). `None` if
/// nothing went.
pub fn prune(
    tabs: &[Tab],
    keep: impl Fn(u64) -> bool,
    gone: &mut Gone,
    why: impl Fn(u64) -> String,
) -> Option<Vec<Tab>> {
    let dropped: Vec<(u64, u64)> = tabs
        .iter()
        .flat_map(|t| &t.parts)
        .filter_map(|p| match *p {
            Part::Pane { id, terminal } if !keep(terminal) => Some((id, terminal)),
            _ => None,
        })
        .collect();
    if dropped.is_empty() {
        return None;
    }
    // Kept structures are valid, so this never fails; one that somehow
    // doesn't read is dropped whole rather than kept half.
    let Ok(mut trees) = trees(tabs) else { return Some(Vec::new()) };
    for (pane, terminal) in dropped {
        let Some(at) = tab_of_pane(&trees, pane) else { continue };
        let tab = trees.remove(at);
        let mut splits = Vec::new();
        let why = why(terminal);
        gone.note(pane, "pane", format!("was closed: {why}"));
        match without(tab.root, pane, &mut splits) {
            Some(root) => trees.insert(at, Tree { id: tab.id, root }),
            None => gone.note(tab.id, "tab", format!("was closed with its last pane: {why}")),
        }
        for s in splits {
            gone.note(s, "split", format!("was undone when a pane in it was closed: {why}"));
        }
    }
    Some(flat(trees))
}
