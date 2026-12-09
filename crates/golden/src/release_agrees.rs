//! The tests that hold a release's own types to a legacy module, while
//! they are still the release's: each reads the other's samples to the
//! same value, field by field (as `Debug` shows them), and encodes it back
//! to the same bytes, which are the golden file's. They go once a live
//! type stops being the release's.

use crate::in_a_row::{decode_in_a_row, encode_in_a_row};
use crate::{GoldenFolder, samples_of_variant, variant_names};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;

/// Every variant of legacy's enum `L` against the release's own `R`, in
/// `group/<variant>.bin` ([`release_agrees`]).
pub fn release_agrees_on_every_variant<L, R>(golden: &GoldenFolder, group: &str, shown: impl Fn(&R) -> String)
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned,
{
    for (number, name) in variant_names::<L>().iter().enumerate() {
        let samples = (&samples_of_variant::<L>(number)[..], &samples_of_variant::<R>(number)[..]);
        release_agrees(golden, &format!("{group}/{name}.bin"), samples, &shown);
    }
}

/// Both ways at once: the release's own `R` reads legacy's samples (the
/// pair's first) as [`release_reads`] says, and legacy reads the
/// release's samples (the pair's second), made from `R`'s own shape, to
/// the same values and encodes them back alike, so a field whose type the
/// release widened gives numbers legacy's can't hold.
pub fn release_agrees<L, R>(golden: &GoldenFolder, file: &str, samples: (&[L], &[R]), shown: impl Fn(&R) -> String)
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned,
{
    let (legacy, release) = samples;
    release_reads::<L, R>(golden, file, legacy, &shown);
    legacy_reads_the_release::<L, R>(file, release, shown);
}

/// The release's own `R` reads `legacy`'s values to the same values,
/// `shown` of each being legacy's `Debug`, and encodes them back alike:
/// the bytes `file` keeps (or, with `YORI_GOLDEN=write`, is written). For
/// values made by hand, which have no counterpart made from `R`.
pub fn release_reads<L, R>(golden: &GoldenFolder, file: &str, legacy: &[L], shown: impl Fn(&R) -> String)
where
    L: Serialize + Debug,
    R: Serialize + DeserializeOwned,
{
    let legacy_bytes = encode_in_a_row(legacy);
    let read: Vec<R> =
        decode_in_a_row(&legacy_bytes).unwrap_or_else(|e| panic!("{file}: the release can't read legacy's bytes: {e}"));
    assert_eq!(
        shown_all(&read, &shown),
        shown_all(legacy, debug),
        "{file}: the release reads legacy's bytes otherwise"
    );
    let release_bytes = encode_in_a_row(&read);
    assert_eq!(release_bytes, legacy_bytes, "{file}: the release encodes otherwise");
    golden.check(file, &release_bytes);
}

/// Legacy reads the release's own samples to the same values and
/// encodes them back alike.
fn legacy_reads_the_release<L, R>(file: &str, release: &[R], shown: impl Fn(&R) -> String)
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize,
{
    let release_bytes = encode_in_a_row(release);
    let read: Vec<L> = decode_in_a_row(&release_bytes)
        .unwrap_or_else(|e| panic!("{file}: legacy can't read the release's samples: {e}"));
    assert_eq!(
        shown_all(&read, debug),
        shown_all(release, shown),
        "{file}: legacy reads the release's samples otherwise"
    );
    assert_eq!(encode_in_a_row(&read), release_bytes, "{file}: legacy encodes the release's samples otherwise");
}

/// A value shown as its `Debug`: how a release type whose every field is
/// legacy's alike is compared.
pub fn debug<T: Debug>(value: &T) -> String {
    format!("{value:?}")
}

fn shown_all<T>(values: &[T], shown: impl Fn(&T) -> String) -> Vec<String> {
    values.iter().map(shown).collect()
}
