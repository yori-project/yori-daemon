//! The run's seed and the numbers drawn from it: the same seed gives the same
//! losses and jitter on every run.

use anyhow::{Result, bail};

/// SplitMix64: small, fast, and the same everywhere for a given seed.
pub(super) struct Rng(u64);

impl Rng {
    /// Seeded from the run's seed and these words (FNV-1a over them), so
    /// each way of each link has a sequence of its own that doesn't
    /// depend on the order links were made in.
    pub(super) fn seeded(seed: u64, words: &[&str]) -> Rng {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ seed;
        for w in words {
            for b in w.bytes().chain([0xff]) {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        Rng(h)
    }

    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// In [0, 1).
    pub(super) fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The variable that runs a scenario with a seed again.
pub(crate) const SEED_VAR: &str = "YORI_SCENARIO_SEED";

/// A seed for a run: [`SEED_VAR`] if it is set (to run one again), else a
/// random one. Set to anything but a number from 0 to 2^64 − 1, the run
/// can't start: it would otherwise run with another seed than asked.
pub(crate) fn run_seed() -> Result<u64> {
    seed_from(std::env::var_os(SEED_VAR))
}

pub(super) fn seed_from(var: Option<std::ffi::OsString>) -> Result<u64> {
    if let Some(value) = var {
        let text = value.to_string_lossy();
        return match text.trim().parse::<u64>() {
            Ok(seed) => Ok(seed),
            Err(_) => bail!("{SEED_VAR} is {text:?}, which isn't a seed (a number from 0 to 18446744073709551615)"),
        };
    }
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    Ok(h.finish())
}
