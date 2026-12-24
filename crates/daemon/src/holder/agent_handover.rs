//! Admission and cancellation for one-shot checked PTY paste.

mod admission;
#[cfg(test)]
mod pty_tests;
mod writer;

use crate::holder::{
    Held,
    program::source::{ExpectedLaunch, ProcessSnapshot},
    sweep::TokenHash,
};
pub(crate) use admission::{Admission, Attempt, OrdinaryInput};
use anyhow::{Context as _, Result, ensure};
use std::sync::Arc;
use tokio::sync::mpsc;
use yori_proto::agent_handover::{Fingerprint, Refusal};
use yori_proto::holder::{
    FromHolder,
    checked::{CheckedPaste, HandoverOrigin},
};

pub(super) enum Job {
    Ordinary(Vec<u8>),
    Checked { paste: CheckedPaste, attempt: Attempt, out: mpsc::Sender<FromHolder> },
}

pub(super) struct Destination {
    process: ProcessSnapshot,
    directory: crate::holder::checked_folder::CheckedFolder,
}

pub(super) struct Intended {
    pub(super) launch: ExpectedLaunch,
}

impl Held {
    pub(super) fn start_writer(
        self: &Arc<Self>,
        descriptor: std::os::fd::OwnedFd,
        queue: std::sync::mpsc::Receiver<Option<Job>>,
    ) -> std::io::Result<()> {
        writer::start(self, descriptor, queue)
    }

    pub(super) fn bind_handover(&self, claimant: u64, origin: HandoverOrigin, intended: &Intended) -> Result<()> {
        let token = self.token.as_deref().context("the handover destination has no launch token")?;
        let process = ProcessSnapshot::capture(self.pid)?;
        ensure!(process.group == self.pid, "the destination foreground process group does not match its launch");
        process.verify_launch(&intended.launch)?;
        let (_, directory) = process.folder()?;
        let launch = Fingerprint::read(&TokenHash::of(token).0).expect("fixed launch hash");
        *self.handover_process.lock().unwrap() = Some(Destination { process, directory });
        *self.admission.lock().unwrap() = Admission::handover(claimant, origin, launch);
        Ok(())
    }

    pub(super) fn ordinary_input(&self, bytes: Vec<u8>) -> OrdinaryInput {
        self.admission.lock().unwrap().ordinary(bytes, |bytes| self.input.send(Some(Job::Ordinary(bytes))).is_ok())
    }

    pub(super) fn checked_input(
        &self,
        claimant: u64,
        paste: CheckedPaste,
        out: mpsc::Sender<FromHolder>,
    ) -> Result<(), Refusal> {
        let mut admission = self.admission.lock().unwrap();
        let attempt = admission.admit(claimant, &paste)?;
        if self.input.send(Some(Job::Checked { paste, attempt: attempt.clone(), out })).is_err() {
            admission.finished(&attempt);
            return Err(Refusal::InputUnavailable);
        }
        Ok(())
    }

    fn admit_paste(&self, paste: &CheckedPaste, attempt: &Attempt) -> Result<(), Refusal> {
        if self.out.lock().unwrap().ring.end() != paste.observed_output {
            return Err(Refusal::InputUnavailable);
        }
        self.check_paste(attempt)
    }

    fn check_paste(&self, attempt: &Attempt) -> Result<(), Refusal> {
        if attempt.cancelled() {
            return Err(Refusal::InputUnavailable);
        }
        let out = self.out.lock().unwrap();
        if out.reaped.is_some() {
            return Err(Refusal::TargetUnavailable);
        }
        drop(out);
        if self.input_mode() != Some(yori_proto::InputMode::Raw) {
            return Err(Refusal::InputUnavailable);
        }
        let process = self.handover_process.lock().unwrap();
        let destination = process.as_ref().ok_or(Refusal::TargetUnavailable)?;
        let (_, directory) = destination.process.folder().map_err(|_| Refusal::TargetUnavailable)?;
        if directory != destination.directory {
            return Err(Refusal::FolderChanged);
        }
        Ok(())
    }
}
