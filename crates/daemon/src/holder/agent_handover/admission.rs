use crate::input_framing::PasteScan;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use yori_proto::agent_handover::{Fingerprint, Refusal};
use yori_proto::holder::checked::HandoverOrigin;

/// Outcome of attempting to admit ordinary terminal input into the PTY writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OrdinaryInput {
    Accepted,
    Closed,
    BlockedByChecked,
}

/// Held under the same lock for ordinary queue admission and checked-write admission.
#[derive(Default)]
pub(crate) struct Admission {
    ordinary: usize,
    framing: PasteScan,
    origin: Option<Origin>,
    active: Option<Attempt>,
    ordinary_uncertain: bool,
}

struct Origin {
    claimant: u64,
    binding: HandoverOrigin,
    launch: Fingerprint,
    consumed: bool,
}

/// One admitted write; cancellation cannot retract already written bytes.
#[derive(Clone)]
pub(crate) struct Attempt {
    request: u64,
    caller: u64,
    cancelled: Arc<AtomicBool>,
}

impl Admission {
    #[cfg(test)]
    pub(super) fn attempted(&self) -> bool {
        self.origin.as_ref().is_some_and(|origin| origin.consumed)
    }

    /// Install once at checked spawn, never when adopting a recovered terminal.
    pub(crate) fn handover(claimant: u64, binding: HandoverOrigin, launch: Fingerprint) -> Self {
        Self { origin: Some(Origin { claimant, binding, launch, consumed: false }), ..Self::default() }
    }

    /// Enqueue under the admission lock. The counter covers queued and in-progress writes.
    pub(crate) fn ordinary(&mut self, bytes: Vec<u8>, enqueue: impl FnOnce(Vec<u8>) -> bool) -> OrdinaryInput {
        if self.active.is_some() {
            return OrdinaryInput::BlockedByChecked;
        }
        let mut next_framing = self.framing.clone();
        next_framing.feed(&bytes);
        if !enqueue(bytes) {
            return OrdinaryInput::Closed;
        }
        self.ordinary += 1;
        self.framing = next_framing;
        OrdinaryInput::Accepted
    }

    /// Ordinary writer completion only; checked receipts must not call this.
    pub(crate) fn ordinary_finished(&mut self) {
        self.ordinary = self.ordinary.checked_sub(1).expect("an ordinary write must have been admitted");
    }

    /// A partial or failed ordinary write makes accepted framing untrustworthy permanently.
    pub(crate) fn ordinary_failed(&mut self) {
        self.ordinary_uncertain = true;
        self.ordinary_finished();
        self.revoke();
    }

    /// Reserve the writer without consuming the one-shot attempt until live checks pass.
    pub(crate) fn admit(
        &mut self,
        claimant: u64,
        paste: &yori_proto::holder::checked::CheckedPaste,
    ) -> Result<Attempt, Refusal> {
        if self.ordinary_uncertain || self.ordinary != 0 || !self.framing.idle() || self.active.is_some() {
            return Err(Refusal::InputUnavailable);
        }
        let origin = self.origin.as_ref().ok_or(Refusal::TargetUnavailable)?;
        if origin.claimant != claimant || origin.binding != paste.origin || origin.launch != paste.launch {
            return Err(Refusal::TargetUnavailable);
        }
        if origin.consumed {
            return Err(Refusal::AlreadyAttempted);
        }
        let attempt = Attempt {
            request: paste.request,
            caller: paste.origin.caller,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        self.active = Some(attempt.clone());
        Ok(attempt)
    }

    /// Consume immediately before the first attempted write, under the admission lock.
    pub(crate) fn consume(&mut self, attempt: &Attempt) -> Result<(), Refusal> {
        let active = self.active.as_ref().ok_or(Refusal::InputUnavailable)?;
        if !Arc::ptr_eq(&active.cancelled, &attempt.cancelled) || attempt.cancelled() {
            return Err(Refusal::InputUnavailable);
        }
        let origin = self.origin.as_mut().ok_or(Refusal::TargetUnavailable)?;
        if origin.consumed {
            return Err(Refusal::AlreadyAttempted);
        }
        origin.consumed = true;
        Ok(())
    }

    /// Release admission after completion/refusal; never clear a newer writer.
    pub(crate) fn finished(&mut self, attempt: &Attempt) {
        if self.active.as_ref().is_some_and(|active| Arc::ptr_eq(&active.cancelled, &attempt.cancelled)) {
            self.active = None;
        }
    }

    /// Stop remaining bytes of this client's request before draining its EOF.
    pub(crate) fn cancel(&self, request: u64, caller: u64) {
        if let Some(active) = &self.active
            && active.request == request
            && active.caller == caller
        {
            active.cancelled.store(true, Ordering::Release);
        }
    }

    /// Kill, Forget or claimant replacement revokes every remaining write and the origin.
    pub(crate) fn revoke(&mut self) {
        if let Some(active) = &self.active {
            active.cancelled.store(true, Ordering::Release);
        }
        self.origin = None;
    }
}

impl Attempt {
    /// Check before each bounded nonblocking write continuation.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests;
