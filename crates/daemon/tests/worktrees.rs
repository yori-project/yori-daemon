//! A machine's git worktrees: the daemon finds the
//! repositories under its home, tells each worktree's facts as git has
//! them now, and removes a linked worktree for its machine's Owner only,
//! never a main checkout. Every home, repository and daemon is in a
//! scratch folder.

mod harness;
mod listing;
mod older_client;
mod order;
mod removal;
mod sizes;
