//! What an end gives every world of its runs: what it checks of a daemon's own
//! files, how it places a machine's build, how it makes a server's static Linux
//! build from its own source, and which of its scenarios may wait for a later
//! task. An end that knows none of the hooks says so ([`EndHooks::none`]), and
//! its runs check what the daemon says, each daemon copies its own build, and a
//! server's build comes only from `YORI_SERVER_BUILD`.
//!
//! A process takes exactly one end's: a world made before any end gave its
//! hooks is refused, and so is a second end's, so no world quietly runs
//! without the checks of its end.

use crate::build_placing::PlacesBuilds;
use crate::daemon_checks::DaemonChecks;
use crate::pending::Waiting;
use anyhow::{Result, anyhow};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Makes the static Linux build for servers that says `version`
/// (`0.4.11+0ae30c8.local`, the `yori` a run uses) from an end's own
/// source: the build, or why there is none. Blocking: it may run a build.
pub type MakesServerBuild = fn(version: &str) -> Result<PathBuf, String>;

/// An end's hooks into every world of its runs.
#[derive(Clone)]
pub struct EndHooks {
    /// The end that gives them (its runner's name, `yori-scenario`): a
    /// process takes one end's.
    pub end: &'static str,
    /// What it checks of its machines' daemons' own files.
    pub checks: Option<Arc<dyn DaemonChecks>>,
    /// How it places a machine's build in its home before its daemon starts.
    pub builds: Option<Arc<dyn PlacesBuilds>>,
    /// How it makes a server's static Linux build from its own source.
    pub server_build: Option<MakesServerBuild>,
    /// Which of its catalog's scenarios may wait for a later task.
    pub waiting: Waiting,
}

impl EndHooks {
    /// The hooks of `end`, which knows no daemon's files, places no build,
    /// makes no server build, and has no scenario waiting.
    pub fn none(end: &'static str) -> EndHooks {
        EndHooks { end, checks: None, builds: None, server_build: None, waiting: Waiting::NONE }
    }
}

/// The hooks this process's end gave, once it has.
static HOOKS: OnceLock<EndHooks> = OnceLock::new();

/// Give every world this process makes from now on `hooks`, as the runner
/// does with its end's, before any world is made. Giving the same end's
/// again does nothing.
///
/// # Panics
///
/// When this process already took another end's hooks: its worlds would
/// check what one end knows with the other's.
pub fn use_end_hooks(hooks: EndHooks) {
    take(&HOOKS, hooks);
}

/// The hooks this process's end gave, or why a world can't be made.
pub(crate) fn end_hooks() -> Result<&'static EndHooks> {
    given(&HOOKS)
}

/// The hooks the core's own tests give their worlds: none, as an end that
/// knows no daemon's files gives.
#[cfg(test)]
pub(crate) fn as_the_cores_tests() {
    use_end_hooks(EndHooks::none("the core's tests"));
}

/// Put `hooks` in `slot`, unless it holds the same end's already.
fn take(slot: &OnceLock<EndHooks>, hooks: EndHooks) {
    let end = hooks.end;
    let taken = slot.get_or_init(|| hooks).end;
    assert_eq!(
        taken, end,
        "this process took the hooks of {taken}, so it can't take those of {end}: one end a process"
    );
}

/// The hooks in `slot`, or why a world can't be made without them.
fn given(slot: &OnceLock<EndHooks>) -> Result<&EndHooks> {
    slot.get().ok_or_else(|| {
        anyhow!(
            "no end gave this process its hooks (`yori_scenario::use_end_hooks`): a world made without them would \
             skip its end's checks of a daemon's files"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_needs_its_ends_hooks_and_a_process_takes_one_ends() {
        let slot = OnceLock::new();
        let refused = given(&slot).err().unwrap().to_string();
        assert!(refused.starts_with("no end gave this process its hooks"), "{refused}");
        take(&slot, EndHooks::none("one-end"));
        take(&slot, EndHooks::none("one-end"));
        assert_eq!(given(&slot).unwrap().end, "one-end");
        let other =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take(&slot, EndHooks::none("another-end"))))
                .unwrap_err();
        let said = other.downcast_ref::<String>().unwrap();
        assert!(said.contains("took the hooks of one-end, so it can't take those of another-end"), "{said}");
    }
}
