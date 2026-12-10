//! Legacy held to the golden bytes captured from 0.1.1
//! (`golden/0.1.1/`), in two kinds of test (`yori_golden`'s):
//!
//! - **legacy and the golden bytes** (`legacy_*`): legacy's samples
//!   encode to their golden file's bytes, and those decode to them. These
//!   stay as long as legacy does.
//! - **0.1.1 and legacy** (`release_*`): 0.1.1's own types, which this
//!   crate's live types still are, read legacy's samples to the same
//!   values, field by field (their `Debug`), and encode them back to the
//!   same bytes, which are the golden file's; and legacy reads 0.1.1's own
//!   samples alike. With `YORI_GOLDEN=write` they write the golden files
//!   instead. Run on the release's tag with this module, they make the
//!   files again. A live type that is 0.1.1's no longer (a status, a
//!   structure or pins, which say more than legacy has a place for) is
//!   said in legacy as legacy's own type, through conversions each way:
//!   the variants holding it are left out of these tests, the golden bytes
//!   alone hold legacy's, and a test of its own shows what this build
//!   leaves out.

mod client;
mod constants;
mod history;
mod holder;

use crate::shape::with_peer;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use yori_golden::{GoldenFolder, debug};

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

/// Every variant of legacy's enum `L` against 0.1.1's own `R`, both read,
/// written and sampled in the shape of a peer of version `shape`.
fn release_agrees_on_every_variant<L, R>(group: &str, shape: u32)
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned + Debug,
{
    with_peer(shape, || yori_golden::release_agrees_on_every_variant::<L, R>(&golden(), group, debug));
}

/// [`release_agrees_on_every_variant`] but for the variants named in
/// `gone`, whose types are 0.1.1's no longer.
fn release_agrees_on_every_variant_but<L, R>(group: &str, shape: u32, gone: &[&str])
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned + Debug,
{
    with_peer(shape, || {
        for (number, name) in yori_golden::variant_names::<L>().iter().enumerate() {
            if gone.contains(name) {
                continue;
            }
            let samples =
                (&yori_golden::samples_of_variant::<L>(number)[..], &yori_golden::samples_of_variant::<R>(number)[..]);
            yori_golden::release_agrees(&golden(), &format!("{group}/{name}.bin"), samples, debug);
        }
    });
}

/// Legacy's samples of `L` against 0.1.1's own of `R`, in `file`, both
/// read, written and sampled in the shape of a peer of version `shape`.
fn release_agrees<L, R>(file: &str, shape: u32, samples: impl FnOnce() -> (Vec<L>, Vec<R>))
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned + Debug,
{
    with_peer(shape, || {
        let (legacy, release) = samples();
        yori_golden::release_agrees(&golden(), file, (&legacy, &release), debug);
    });
}
