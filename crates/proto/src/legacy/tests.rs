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

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

/// Every variant of legacy's enum `L` against 0.1.1's own `R`, but for
/// the variants named in `gone`, whose types are 0.1.1's no longer, and
/// the samples of `R` that aren't `carried` in legacy (a case of an inner
/// enum only major 1 sends).
fn release_agrees_on_every_variant_but<L, R>(group: &str, gone: &[&str], carried: impl Fn(&R) -> bool)
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned + Debug,
{
    for (number, name) in yori_golden::variant_names::<L>().iter().enumerate() {
        if gone.contains(name) {
            continue;
        }
        let mut release = yori_golden::samples_of_variant::<R>(number);
        release.retain(&carried);
        let samples = (&yori_golden::samples_of_variant::<L>(number)[..], &release[..]);
        yori_golden::release_agrees(&golden(), &format!("{group}/{name}.bin"), samples, as_legacy_shows);
    }
}

/// Legacy's samples of `L` against 0.1.1's own of `R`, in `file`.
fn release_agrees<L, R>(file: &str, samples: impl FnOnce() -> (Vec<L>, Vec<R>))
where
    L: Serialize + DeserializeOwned + Debug,
    R: Serialize + DeserializeOwned + Debug,
{
    let (legacy, release) = samples();
    yori_golden::release_agrees(&golden(), file, (&legacy, &release), as_legacy_shows);
}

/// What this build's own value shows of what legacy carries: its `Debug`
/// but for the fields legacy has no place for, which a value read from
/// legacy has as saying nothing: whether a person is the receiver's own
/// device, whom a checked end counts a member as, who ended or removed a
/// terminal, and why a transfer failed as a value.
fn as_legacy_shows(value: &impl Debug) -> String {
    const UNSAID: [&str; 7] = [
        ", this_device: false",
        ", counted_as: None, this_connection: false",
        ", ended_by: None",
        ", mic: false",
        ", mic_ready: false",
        ", refusal: None",
        ", is_sandbox: false",
    ];
    let shown = UNSAID.iter().fold(format!("{value:?}"), |shown, unsaid| shown.replace(unsaid, ""));
    let shown = without_in(&shown, "TerminalEnded {", ", by: None");
    let shown = without_in(&shown, "TerminalRemoved { session:", ", by: None");
    without_in(&shown, "HomeRelay {", ", custom: false")
}

/// `shown` without `field` in each value that starts at `value` (up to
/// its first closing brace).
fn without_in(shown: &str, value: &str, field: &str) -> String {
    let mut out = String::new();
    let mut rest = shown;
    while let Some(at) = rest.find(value) {
        let (before, from) = rest.split_at(at);
        let end = from.find('}').unwrap_or(from.len());
        out.push_str(before);
        out.push_str(&from[..end].replacen(field, "", 1));
        rest = &from[end..];
    }
    out.push_str(rest);
    out
}
