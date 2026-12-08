//! A person told the sizes on disk of a machine's worktrees (S-121): the daemon
//! answers a list at once, without the sizes it hasn't measured, and sends the
//! same list once more by itself when it has. Protocol people only; worktrees
//! are named by their path from the machine's home.

use super::Person;
use super::worktrees::{at, describe};
use crate::Machine;
use crate::client::{self, Reply};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, Repository, ServerMsg};

/// The repositories of a reply that is a `WorktreeList`.
fn listed(reply: &Reply) -> Option<Vec<Repository>> {
    match reply {
        Reply::Answer(answer) => match &**answer {
            ServerMsg::WorktreeList { repositories, .. } => Some(repositories.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Each worktree's path and size, in the order listed.
fn sizes(repositories: &[Repository]) -> Vec<(&str, Option<u64>)> {
    repositories.iter().flat_map(|r| &r.worktrees).map(|w| (w.path.as_str(), w.size)).collect()
}

impl Person {
    /// Ask `machine` once for its worktrees, which must be exactly
    /// `paths`, in this order: the answer comes at once with no size for
    /// any of them (the daemon has measured none yet), and then, with
    /// nothing asked again, the same list under the same request with
    /// every size. Their sizes in bytes, in that order.
    pub async fn is_told_sizes_once_measured(&self, machine: &Machine, paths: &[&str]) -> Result<Vec<u64>> {
        let what = format!("is listed {paths:?} on {} unmeasured, then told their sizes unasked", machine.name());
        self.step(what, async {
            let c = self.client_on(machine)?;
            let full = paths.iter().map(|path| at(machine, path)).collect::<Result<Vec<_>>>()?;
            self.begin_step();
            let id = c.send_request(|id| ClientMsg::Worktrees { id })?;
            // Both answers to the one request, as they come.
            let both = |v: &client::View| {
                let lists: Vec<_> = v.replies.iter().filter(|(_, of, _)| *of == Some(id)).collect();
                (lists.len() >= 2).then(|| lists.iter().filter_map(|(_, _, reply)| listed(reply)).collect::<Vec<_>>())
            };
            let Some(lists) = c.wait_for(CHECK_TIMEOUT, both).await else {
                let first = c.answer(id, CHECK_TIMEOUT).await;
                bail!("{self} wasn't sent the list twice within {}: {first:?}", client::secs(CHECK_TIMEOUT));
            };
            let [first, second] = &lists[..] else { bail!("{self}'s ask was answered otherwise: {lists:?}") };
            let unmeasured: Vec<(&str, Option<u64>)> = full.iter().map(|path| (path.as_str(), None)).collect();
            if sizes(first) != unmeasured {
                bail!("the first answer isn't {paths:?}, none measured:\n{}", describe(first));
            }
            let measured: Vec<u64> = sizes(second).iter().filter_map(|(_, size)| *size).collect();
            let same_worktrees = sizes(second).iter().map(|(path, _)| *path).eq(full.iter().map(String::as_str));
            if !same_worktrees || measured.len() != paths.len() {
                bail!("the second answer isn't {paths:?}, each with its size:\n{}", describe(second));
            }
            Ok(measured)
        })
        .await
    }
}
