//! What the daemon keeps of the worktrees under its home: the repositories
//! found and the search that finds them, the order of its lists and
//! removals, and the size on disk of each linked worktree.

use super::search::Scope;
use super::{Bounds, Generations, Repositories, Sizes};
use crate::config::Config;
use crate::settings::Worktrees;
use std::sync::Arc;

/// The daemon's worktrees, as it keeps them between answers.
pub(crate) struct Kept {
    /// The repositories found under the home, and the search that finds
    /// them.
    pub(crate) repositories: Arc<Repositories>,
    /// The order of this daemon's lists of worktrees and its removals.
    pub(crate) generations: Arc<Generations>,
    /// The size on disk of each linked worktree, and the measuring of
    /// those not known yet.
    pub(crate) sizes: Arc<Sizes>,
}

impl Kept {
    /// Nothing found or measured yet, for the daemon `config` makes.
    pub(crate) fn of(config: &Config, folders: Worktrees) -> Kept {
        Kept {
            repositories: Repositories::new(
                Scope::new(config.places.home.clone(), folders),
                config.home.clone(),
                Bounds::REAL,
                config.log.clone(),
            ),
            generations: Generations::new(config.home.clone(), config.log.clone()),
            sizes: Sizes::new(config.home.clone(), config.log.clone()),
        }
    }
}
