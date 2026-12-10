//! Golden bytes, for tests: what a released build encoded, kept as files
//! that later builds are held to ([`GoldenFolder`]); samples of any serde
//! type that reads its own shape ([`samples`]), so two copies of one type
//! (a release's and a frozen copy of it) are filled alike, field by field;
//! and the two kinds of test that hold a legacy module to them, for types
//! postcard encodes ([`legacy_holds`], [`release_agrees`]).
//!
//! Only tests use it: no shipped crate depends on it.

mod folder;
mod in_a_row;
mod legacy_holds;
mod listed;
mod release_agrees;
mod sample;
mod variant_names;

pub use folder::GoldenFolder;
pub use in_a_row::{decode_in_a_row, encode_in_a_row};
pub use legacy_holds::{legacy_holds, legacy_holds_every_variant};
pub use listed::listed;
pub use release_agrees::{debug, release_agrees, release_agrees_on_every_variant, release_reads};
pub use sample::{sample, samples, samples_of_variant};
pub use variant_names::variant_names;
