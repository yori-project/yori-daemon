//! An interface's carrier, as its fingerprint counts it: its own
//! carrier changes, and those of the devices beneath it that a network comes in
//! by. A bridge's or a bond's ports are found by their master, and a VLAN's
//! link by its lower link; followed down only through physical devices and the
//! stacking kinds (bond, team, VLAN), never into another namespace, and at most
//! [`LEVELS`] deep. So a container's veth or a virtual machine's tap
//! joining a bridge changes nothing, while the bridge's physical port
//! dropping is a change of the bridge's network.

use super::reading::{Link, LinkKind};
use std::collections::{HashMap, HashSet};

/// How many levels of devices beneath an interface count.
const LEVELS: usize = 4;

/// The carrier fingerprint of the interface numbered `index` among
/// `links`: its own carrier's, and that of every device beneath it that
/// counts, added together. `None` when it isn't among them.
pub(crate) fn fingerprint(links: &[Link], index: u32) -> Option<u64> {
    let by_index: HashMap<u32, &Link> = links.iter().map(|link| (link.index, link)).collect();
    let top = by_index.get(&index)?;
    let mut seen = HashSet::from([index]);
    let mut level = vec![*top];
    let mut count = top.carrier;
    for _ in 0..LEVELS {
        let beneath: Vec<&Link> = level
            .iter()
            .flat_map(|above| beneath(links, &by_index, above))
            .filter(|link| counts(link) && seen.insert(link.index))
            .collect();
        count = beneath.iter().fold(count, |count, link| count.wrapping_add(link.carrier));
        level = beneath;
    }
    Some(count)
}

/// The devices directly beneath `above`: its ports, and the link it is
/// stacked on.
fn beneath<'a>(links: &'a [Link], by_index: &HashMap<u32, &'a Link>, above: &Link) -> Vec<&'a Link> {
    let ports = links.iter().filter(|link| link.master == Some(above.index));
    let lower = above.lower.filter(|lower| *lower != above.index).and_then(|lower| by_index.get(&lower).copied());
    ports.chain(lower).collect()
}

/// Whether a device's carrier counts for an interface above it.
fn counts(link: &Link) -> bool {
    matches!(link.kind, LinkKind::Physical | LinkKind::Stacking)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(index: u32, carrier: u64, kind: LinkKind, master: Option<u32>, lower: Option<u32>) -> Link {
        Link { index, name: format!("if{index}"), carrier, kind, master, lower }
    }

    /// A bridge (10) with a physical port (2) and a bond (3) of one
    /// physical port (4); a VLAN (5) on another physical device (6).
    fn machine() -> Vec<Link> {
        vec![
            link(10, 1, LinkKind::Other, None, None),
            link(2, 1, LinkKind::Physical, Some(10), Some(2)),
            link(3, 1, LinkKind::Stacking, Some(10), None),
            link(4, 1, LinkKind::Physical, Some(3), None),
            link(5, 1, LinkKind::Stacking, None, Some(6)),
            link(6, 1, LinkKind::Physical, None, None),
        ]
    }

    fn flapped(mut links: Vec<Link>, index: u32) -> Vec<Link> {
        links.iter_mut().filter(|link| link.index == index).for_each(|link| link.carrier += 2);
        links
    }

    #[test]
    fn a_bridge_s_physical_port_a_port_of_a_bond_under_it_and_a_vlan_s_link_move_their_counters() {
        let before = fingerprint(&machine(), 10);
        assert_ne!(fingerprint(&flapped(machine(), 2), 10), before, "the bridge's physical port");
        assert_ne!(fingerprint(&flapped(machine(), 4), 10), before, "the port of the bond under the bridge");
        assert_ne!(fingerprint(&flapped(machine(), 6), 5), fingerprint(&machine(), 5), "the vlan's link");
        assert_eq!(fingerprint(&flapped(machine(), 6), 10), before, "a device not beneath the bridge");
    }

    #[test]
    fn a_veth_or_tap_joining_a_bridge_and_a_link_in_another_namespace_count_for_nothing() {
        let before = fingerprint(&machine(), 10);
        let mut joined = machine();
        joined.push(link(20, 7, LinkKind::Other, Some(10), Some(99)));
        joined.push(link(21, 3, LinkKind::Other, Some(10), None));
        assert_eq!(fingerprint(&joined, 10), before, "a veth and a tap joining the bridge");
        // A VLAN whose link is in another namespace says no lower link
        // here (the adapter leaves out one with a namespace id), so a
        // device with that index here is never its.
        let mut elsewhere = machine();
        elsewhere.push(link(30, 1, LinkKind::Stacking, None, None));
        elsewhere.push(link(31, 1, LinkKind::Physical, None, None));
        assert_eq!(fingerprint(&flapped(elsewhere, 31), 30), Some(1));
    }

    #[test]
    fn nothing_below_four_levels_counts() {
        // A chain of bonds, each the port of the one above: 1 above 2
        // above … above 6.
        let chain: Vec<Link> =
            (1..=6).map(|index| link(index, 1, LinkKind::Stacking, (index > 1).then(|| index - 1), None)).collect();
        let before = fingerprint(&chain, 1);
        assert_ne!(fingerprint(&flapped(chain.clone(), 5), 1), before, "four levels down");
        assert_eq!(fingerprint(&flapped(chain, 6), 1), before, "five levels down");
    }
}
