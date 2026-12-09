//! The capability registry: every capability once, with the protocol it
//! belongs to and the release it came in; the constants code names each
//! one by; and the check that none is removed within a major.

pub(crate) mod constants;
pub(crate) mod registry;
pub(crate) mod removal;
#[cfg(test)]
mod tests;
