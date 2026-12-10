//! The capability check: within a major, a capability the last release
//! had is never removed, nor moved to another protocol.

use std::collections::BTreeSet;

use super::registry::Registry;
use crate::breach::{Breach, Rule};

/// Every capability of `released` that `current` no longer has in the
/// same protocol, except in a protocol that dropped a major (the last
/// release had two, and the schemas no longer hold the earlier): what
/// only the earlier needed may go with it.
pub(crate) fn removed_capabilities(released: &Registry, current: &Registry, dropped: &BTreeSet<String>) -> Vec<Breach> {
    released
        .capabilities
        .iter()
        .filter(|old| !dropped.contains(&old.protocol))
        .filter(|old| !current.capabilities.iter().any(|new| new.name == old.name && new.protocol == old.protocol))
        .map(|old| {
            let found = format!("removed from the {} protocol within its major", old.protocol);
            Breach::new(Rule::CapabilityRemoved, old.name.as_str(), found)
        })
        .collect()
}
