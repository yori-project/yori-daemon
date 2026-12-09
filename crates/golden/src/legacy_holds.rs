//! The tests that last as long as a legacy module does: its samples
//! encode to the golden bytes, and those decode to them.

use crate::in_a_row::{decode_in_a_row, encode_in_a_row};
use crate::{GoldenFolder, samples_of_variant, variant_names};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;

/// Every variant of legacy's enum `L`, in `group/<variant>.bin`: its
/// samples encode to the golden bytes and they decode to them, and the
/// folder holds no file for a variant `L` lacks.
pub fn legacy_holds_every_variant<L>(golden: &GoldenFolder, group: &str)
where
    L: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let names = variant_names::<L>();
    for (number, name) in names.iter().enumerate() {
        legacy_holds(golden, &format!("{group}/{name}.bin"), &samples_of_variant::<L>(number));
    }
    assert_eq!(golden.names(group).len(), names.len(), "{group} holds files for variants legacy lacks");
}

/// `samples`, one after another, encode to `file`'s golden bytes, and
/// they decode to them.
pub fn legacy_holds<L>(golden: &GoldenFolder, file: &str, samples: &[L])
where
    L: Serialize + DeserializeOwned + PartialEq + Debug,
{
    let kept = golden.read(file);
    assert_eq!(encode_in_a_row(samples), kept, "{file}: legacy encodes otherwise");
    let read: Vec<L> = decode_in_a_row(&kept).unwrap_or_else(|e| panic!("{file}: legacy can't read it: {e}"));
    assert_eq!(read, samples, "{file}: legacy reads otherwise");
}
