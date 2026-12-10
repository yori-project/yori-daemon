//! Legacy's types as Yori's own, and Yori's own as legacy's, in this one
//! place: what this crate's legacy speakers of pairing, moving and the
//! direct paths say and read. Every own value converts; a legacy value
//! that is no longer one (a hello at another pairing version, a relay's
//! address that doesn't read) is refused, saying why.

mod direct;
mod moving;
mod pair;
