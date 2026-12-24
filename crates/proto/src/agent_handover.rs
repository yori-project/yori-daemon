//! Checked, private agent launch and explicit one-shot paste messages.

mod checked;
mod redacted;

pub use crate::holder::checked::{Fingerprint, InvalidFingerprint};
pub use checked::{Command, ReviewedBrief, SourceAddress};

/// A descriptor of the exact source reviewed on one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// Exact source IDs and reviewed folder.
    pub address: SourceAddress,
    /// Immutable observation binding, not authorization.
    pub observation: Fingerprint,
}

/// Start a separate private terminal without changing the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// Source whose facts must still match at commitment.
    pub source: Source,
    /// Installed executable and literal arguments, never shell text.
    pub command: Command,
    /// Terminal columns.
    pub cols: u16,
    /// Terminal rows.
    pub rows: u16,
    /// Keep the destination terminal after its program exits.
    pub keep: bool,
}

/// A destination created by checked handover, on its original connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Exact destination session ID.
    pub session: u64,
    /// Exact destination terminal ID.
    pub terminal: u64,
    /// Exact destination launch binding, not authorization.
    pub launch: Fingerprint,
    /// The source reviewed for this destination.
    pub source: Source,
}

/// A user-confirmed prompt paste; does not submit or add Enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paste {
    /// Destination, checked again before input.
    pub target: Target,
    /// Reviewed text, deliberately redacted from diagnostics.
    pub brief: ReviewedBrief,
}

/// A handover request, never replayed after reconnecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Inspect the source before collecting and reviewing context.
    Observe(SourceAddress),
    /// Directly start the reviewed installed command.
    Start(Start),
    /// Write a reviewed brief once, after explicit readiness confirmation.
    Paste(Paste),
}

/// A checked handover outcome; no response contains brief text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Source facts for review on this connection.
    Source(Source),
    /// Exact destination created, with its one-shot paste binding.
    Started(Target),
    /// Start was dispatched but no definite result survived; never retry automatically.
    StartUncertain,
    /// All delimiters and brief bytes written, not acknowledged by an agent.
    Pasted { bytes_written: u32 },
    /// Nothing was written or started by this request.
    Refused(Refusal),
    /// Write attempted; never retry, even if the receipt was lost.
    Incomplete { bytes_written: Option<u32> },
}

/// A zero-effect refusal. Unknown wire reasons are never success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Refusal {
    /// Required peer capability is absent.
    Unsupported = 1,
    /// The caller is not currently a machine owner.
    NotOwner = 2,
    /// The exact source cannot be reached.
    SourceUnavailable = 3,
    /// The reviewed source changed.
    SourceChanged = 4,
    /// Source or destination is shared.
    Shared = 5,
    /// A source or destination starter is not a current machine owner.
    StarterNotOwner = 6,
    /// The reviewed working directory changed.
    FolderChanged = 7,
    /// The installed executable or arguments changed.
    CommandChanged = 8,
    /// A bounded typed request could not be read.
    InvalidRequest = 9,
    /// The exact destination is no longer available.
    TargetUnavailable = 10,
    /// Live process, input or observed paste-mode checks failed.
    InputUnavailable = 11,
    /// This destination's write attempt was already consumed.
    AlreadyAttempted = 12,
    /// The daemon is handing over to another instance.
    Restarting = 13,
    /// Direct spawn failed without a shell fallback.
    StartFailed = 14,
}

#[cfg(test)]
mod tests;

impl Refusal {
    pub(crate) fn from_code(reason: i32) -> Self {
        const REASONS: [Refusal; 14] = [
            Refusal::Unsupported,
            Refusal::NotOwner,
            Refusal::SourceUnavailable,
            Refusal::SourceChanged,
            Refusal::Shared,
            Refusal::StarterNotOwner,
            Refusal::FolderChanged,
            Refusal::CommandChanged,
            Refusal::InvalidRequest,
            Refusal::TargetUnavailable,
            Refusal::InputUnavailable,
            Refusal::AlreadyAttempted,
            Refusal::Restarting,
            Refusal::StartFailed,
        ];
        reason
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| REASONS.get(index))
            .copied()
            .unwrap_or(Refusal::InvalidRequest)
    }
}
