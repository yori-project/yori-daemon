//! What Yori may set up on a machine once its owner agrees.
//!
//! A **step** is one such thing: setting up the installed agents is the first.
//! It covers **items** (each agent), and each item has **parts**: one entry in
//! one file. What the owner wants of a step is [`Wanted`]; [`reconcile()`] makes
//! the parts match it. Every answer, crash, retry and update goes through that
//! one path, so doing any of it twice changes nothing.
//!
//! This crate decides and edits files. Who may answer, where the answers are
//! kept and when to look again are the daemon's.

pub mod agents;
pub mod command;
mod guard;
mod part;
mod reconcile;
mod wanted;

pub use part::{Environment, Item, PartKey, PartSpec, Parts, Presence, Reason, Step};
pub use reconcile::{Outcome, reconcile};
pub use wanted::{Answer, Failure, Pending, Standing, Wanted, Written};
