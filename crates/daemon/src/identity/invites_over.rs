//! Invites over before the daemon starts: taken away from the trust
//! store first.

use super::now;
use std::path::Path;
use yori_net::trust::{self, Trust};

/// Invites that expired while no daemon ran, and those whose joins were all
/// taken, go from `store` and from `home`'s store now, with their verifiers,
/// before anything else reads it: what
/// to log of it.
pub(super) fn take_over_invites_away(home: &Path, store: &mut Trust, problems: &mut Vec<String>) -> Vec<String> {
    let expired = store.prune_invites(now());
    let all_taken = store.prune_joins_all_taken();
    if expired.is_empty() && all_taken.is_empty() {
        return Vec::new();
    }
    if let Err(e) = trust::save(home, store) {
        problems.push(format!("{}: invites that are over couldn't be taken away ({e:#})", trust::TRUST_FILE));
        return Vec::new();
    }
    let revoked = |id: &u64| format!("invite {} was revoked after 3 failed joins", trust::show_id(*id));
    let mut said: Vec<String> = all_taken.iter().map(revoked).collect();
    if !expired.is_empty() {
        said.push(format!(
            "{} invite{} expired while the daemon was stopped and {} taken away",
            expired.len(),
            if expired.len() == 1 { "" } else { "s" },
            if expired.len() == 1 { "was" } else { "were" }
        ));
    }
    said
}
