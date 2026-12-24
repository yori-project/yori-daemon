use super::Environment;
use anyhow::{Context as _, Result, ensure};
use std::{collections::BTreeSet, ffi::OsString, os::unix::ffi::OsStringExt as _};

const MAX_BYTES: usize = 1 << 20;
const MAX_RECORDS: usize = 4096;

#[derive(Default)]
pub(super) struct Records {
    environment: Environment,
    names: BTreeSet<OsString>,
    pending: Vec<u8>,
    bytes: usize,
    complete: bool,
}

impl Records {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<bool> {
        ensure!(!self.complete, "login environment has trailing bytes");
        self.bytes = self.bytes.checked_add(bytes.len()).context("login environment is too large")?;
        ensure!(self.bytes <= MAX_BYTES, "login environment is too large");
        for piece in bytes.split_inclusive(|byte| *byte == 0) {
            ensure!(!self.complete, "login environment has trailing bytes");
            match piece.strip_suffix(&[0]) {
                Some(record) => {
                    self.pending.extend_from_slice(record);
                    self.record()?;
                }
                None => self.pending.extend_from_slice(piece),
            }
        }
        Ok(self.complete)
    }

    pub(super) fn finish(self) -> Result<Environment> {
        ensure!(self.complete, "login environment is incomplete");
        Ok(self.environment)
    }

    fn record(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            self.complete = true;
            return Ok(());
        }
        ensure!(self.environment.len() < MAX_RECORDS, "login environment has too many entries");
        let separator =
            self.pending.iter().position(|byte| *byte == b'=').context("invalid login environment entry")?;
        ensure!(separator > 0, "invalid login environment name");
        let name = OsString::from_vec(self.pending[..separator].to_vec());
        ensure!(self.names.insert(name.clone()), "duplicate login environment name");
        let value = OsString::from_vec(self.pending[separator + 1..].to_vec());
        self.environment.push((name, value));
        self.pending.clear();
        Ok(())
    }
}
