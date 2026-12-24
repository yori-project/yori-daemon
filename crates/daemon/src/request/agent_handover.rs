//! Checked source observations and private agent handover requests.

mod binding;
pub(crate) mod cancellation;
mod command;
mod operations;
mod paste;
mod source;

pub(crate) use source::HandoverSource;

#[cfg(test)]
mod tests;
