//! Scenarios that wait for a later task: the user stories S-050…S-059 are
//! written at the start of part 2, with the harness's app actor, before the app
//! could do what they ask. Each one's first line was `w.needs(&[…])?` with the
//! tasks its story needed: while any of them is in its end's `UNBUILT`
//! ([`Waiting::unbuilt`]), the run ends there as **pending** (`PEND`, no
//! run folder, neither passed nor failed), saying what it waits for. Every
//! task of part 2 is built, so no story calls it now and both ends' lists
//! are empty; they stay for a later milestone's stories.
//!
//! Only a scenario its end's `MAY_PEND` ([`Waiting::may_pend`]) lists with
//! those tasks may be pending; any other run that says it is pending fails,
//! and so does one waiting for a task that isn't in `UNBUILT` (each end's
//! `tests/catalog.rs` checks both lists against the catalog and the
//! roadmap, and the app's that each story really ends pending). So nothing
//! stays pending for ever: a task that lands takes itself out of
//! `UNBUILT`, and a story whose tasks are all built comes out of
//! `MAY_PEND` and runs.

/// Which of an end's scenarios may wait for a later task, as the end gives
/// them in its catalog (its `UNBUILT` and `MAY_PEND`): every world of its
/// runs reads them ([`crate::EndHooks`]), and its catalog check holds them
/// to the catalog and the roadmap (`crate_checks::catalog`).
#[derive(Debug, Clone, Copy)]
pub struct Waiting {
    /// The roadmap's tasks that aren't built yet and that a scenario may
    /// wait for, each with what it builds (the end's roadmap,
    /// `crate_checks::catalog::EndCatalog::roadmap`).
    /// A task takes itself out when it lands.
    pub unbuilt: &'static [(&'static str, &'static str)],
    /// The only scenarios that may end as pending, by catalog id, each with
    /// the tasks its story needs: its
    /// scenario names exactly these in `w.needs(..)`, and is pending while
    /// any of them is in `unbuilt`.
    pub may_pend: &'static [(&'static str, &'static [&'static str])],
}

impl Waiting {
    /// No scenario waits, and no task is left to wait for.
    pub const NONE: Waiting = Waiting { unbuilt: &[], may_pend: &[] };

    /// The tasks `may_pend` gives scenario `id`, if it lists it.
    pub fn tasks_of(&self, id: &str) -> Option<&'static [&'static str]> {
        self.may_pend.iter().find(|(i, _)| *i == id).map(|(_, t)| *t)
    }

    /// What `task` builds, while it isn't built.
    pub fn unbuilt(&self, task: &str) -> Option<&'static str> {
        self.unbuilt.iter().find(|(t, _)| *t == task).map(|(_, what)| *what)
    }

    /// Whether a run of `id` that said it waits for `tasks` may be pending
    /// ([`may_pend`]): otherwise why it fails instead.
    pub(crate) fn allows(&self, id: &str, tasks: &[&str]) -> std::result::Result<(), String> {
        may_pend(id, tasks, self.may_pend, self.unbuilt)
    }
}

/// Whether a run of `id` that said it waits for `tasks` may be pending:
/// only while each is in `unbuilt`, and only if `allowed` lists `id` with
/// each of them. Otherwise why it fails instead.
fn may_pend(
    id: &str,
    tasks: &[&str],
    allowed: &[(&str, &[&str])],
    unbuilt: &[(&str, &str)],
) -> std::result::Result<(), String> {
    if tasks.is_empty() {
        return Err("it waits for nothing: it fails".into());
    }
    if let Some(built) = tasks.iter().find(|t| !unbuilt.iter().any(|(u, _)| u == *t)) {
        return Err(format!("{built} is built now, so nothing may wait for it: it fails"));
    }
    let Some((_, listed)) = allowed.iter().find(|(i, _)| *i == id) else {
        return Err(format!("{id} may not be pending (it isn't in MAY_PEND): it fails"));
    };
    if let Some(other) = tasks.iter().find(|t| !listed.contains(t)) {
        return Err(format!("{id} may wait only for {} (MAY_PEND), not {other}: it fails", listed.join(", ")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_listed_scenario_may_wait_and_only_for_its_tasks_while_they_are_unbuilt() {
        let unbuilt = [("T5.6", "the sidebar"), ("T5.7", "the strip")];
        let allowed: [(&str, &[&str]); 1] = [("S-050", &["T5.6", "T5.7"])];
        assert_eq!(may_pend("S-050", &["T5.6"], &allowed, &unbuilt), Ok(()));
        assert_eq!(may_pend("S-050", &["T5.7"], &allowed, &unbuilt), Ok(()));
        let other = may_pend("S-051", &["T5.6"], &allowed, &unbuilt).unwrap_err();
        assert!(other.contains("S-051 may not be pending"), "{other}");
        let wrong = may_pend("S-050", &["T5.8"], &allowed, &[("T5.8", "x")]).unwrap_err();
        assert!(wrong.contains("S-050 may wait only for T5.6, T5.7 (MAY_PEND), not T5.8"), "{wrong}");
        let built = may_pend("S-050", &["T5.6"], &allowed, &[]).unwrap_err();
        assert!(built.contains("T5.6 is built now"), "{built}");
        assert!(may_pend("S-050", &[], &allowed, &unbuilt).is_err());
    }
}
