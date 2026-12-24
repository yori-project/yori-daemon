use crate::v17::link::Link;
use crate::{Error, SessionId, Size, Started, TerminalId};
use std::{fmt, path::PathBuf, sync::Arc};
use yori_proto::agent_handover as proto;

/// Exact private source and the folder the user is reviewing.
#[derive(Debug)]
pub struct HandoverSourceRequest {
    /// Exact source session ID.
    pub session: SessionId,
    /// Exact source terminal ID.
    pub terminal: TerminalId,
    /// Reviewed absolute remote folder.
    pub folder: PathBuf,
}

/// The catalog's detected absolute executable, before wrapping in a login shell.
#[derive(Debug)]
pub struct HandoverCommand {
    /// Discovered installed executable on the source machine.
    pub executable: PathBuf,
    /// Literal catalog arguments, excluding the executable and any brief.
    pub arguments: Vec<String>,
}

/// Reviewed exact source, pinned to the original client connection.
pub struct HandoverSource {
    pub(super) inner: proto::Source,
    pub(super) link: Arc<Link>,
}

/// A handover destination; not constructible from an ordinary listed terminal.
pub struct HandoverTarget {
    pub(super) inner: proto::Target,
    pub(super) link: Arc<Link>,
}

/// A separately confirmed launch; consumes the reviewed source descriptor.
pub struct StartHandover {
    /// Source observed before review.
    pub source: HandoverSource,
    /// Installed underlying agent command.
    pub command: HandoverCommand,
    /// Initial terminal size.
    pub size: Size,
    /// Keep the destination after exit; does not preserve handover paste authority.
    pub keep: bool,
}

/// Exact destination IDs and the original-connection paste binding.
pub struct HandoverStarted {
    /// Newly created private terminal.
    pub started: Started,
    /// One-shot explicitly confirmed paste destination.
    pub target: HandoverTarget,
}

/// Entire framed paste was written, without an Enter or agent acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoverPasted {
    /// Brief bytes, excluding bracketed-paste delimiters.
    pub bytes_written: u32,
}

/// Bounded reviewed UTF-8 text, redacted from diagnostics and never persisted here.
#[derive(Debug)]
pub struct ReviewedBrief(pub(super) proto::ReviewedBrief);

/// A zero-effect refusal, independent from uncertain transport/start/write outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverRefusal {
    /// This peer does not implement the checked operation.
    Unsupported,
    /// The caller is not a current machine owner.
    NotOwner,
    /// The exact source cannot be reached.
    SourceUnavailable,
    /// The reviewed source changed.
    SourceChanged,
    /// Source or destination is shared.
    Shared,
    /// A starter is not a current machine owner.
    StarterNotOwner,
    /// The reviewed folder changed.
    FolderChanged,
    /// The chosen installed executable changed.
    CommandChanged,
    /// A request exceeded its typed bounds.
    InvalidRequest,
    /// The exact destination cannot be reached.
    TargetUnavailable,
    /// Live process, input or observed paste mode cannot be checked.
    InputUnavailable,
    /// A write was already attempted for this destination.
    AlreadyAttempted,
    /// The daemon is changing instances.
    Restarting,
    /// Launch failed definitely before dispatch.
    StartFailed,
}

/// No automatic retries: a transport loss or uncertain start may have had an effect.
#[derive(Debug)]
pub enum HandoverError {
    /// A definite zero-effect refusal.
    Refused(HandoverRefusal),
    /// A destination may have been created; inspect the normal listing.
    StartUncertain,
    /// An attempted write may have delivered bytes; never retry.
    PasteIncomplete {
        /// Brief bytes confirmed written, or unknown after a lost receipt.
        bytes_written: Option<u32>,
    },
    /// Transport failure, never evidence that no destination or input exists.
    Transport(Error),
}

impl HandoverSource {
    /// Exact source session.
    pub fn session(&self) -> SessionId {
        SessionId::new(yori_proto::id_address(self.inner.address.session()))
    }
    /// Exact source terminal.
    pub fn terminal(&self) -> TerminalId {
        TerminalId::new(yori_proto::id_address(self.inner.address.terminal()))
    }
    /// Reviewed absolute remote folder.
    pub fn folder(&self) -> PathBuf {
        PathBuf::from(self.inner.address.folder())
    }
}

impl HandoverTarget {
    /// Exact destination session.
    pub fn session(&self) -> SessionId {
        SessionId::new(yori_proto::id_address(self.inner.session))
    }
    /// Exact destination terminal.
    pub fn terminal(&self) -> TerminalId {
        TerminalId::new(yori_proto::id_address(self.inner.terminal))
    }
    /// Reviewed folder shared with the source at launch.
    pub fn folder(&self) -> PathBuf {
        PathBuf::from(self.inner.source.address.folder())
    }
}

impl ReviewedBrief {
    /// Validate without normalizing or echoing invalid text.
    pub fn new(text: String) -> Result<Self, HandoverRefusal> {
        proto::ReviewedBrief::new(text).map(Self).map_err(HandoverRefusal::from_proto)
    }
}

impl HandoverSourceRequest {
    pub(super) fn into_proto(self) -> Result<proto::SourceAddress, HandoverError> {
        let invalid = || HandoverError::Refused(HandoverRefusal::InvalidRequest);
        let session = yori_proto::parse_id(self.session.as_str()).ok_or_else(invalid)?;
        let terminal = yori_proto::parse_id(self.terminal.as_str()).ok_or_else(invalid)?;
        let folder = self.folder.to_str().ok_or_else(invalid)?.to_owned();
        proto::SourceAddress::new(session, terminal, folder).map_err(|_| invalid())
    }
}

impl HandoverCommand {
    pub(super) fn into_proto(self) -> Result<proto::Command, HandoverError> {
        let invalid = || HandoverError::Refused(HandoverRefusal::InvalidRequest);
        let executable = self.executable.to_str().ok_or_else(invalid)?.to_owned();
        proto::Command::new(executable, self.arguments).map_err(|_| invalid())
    }
}

impl HandoverRefusal {
    pub(crate) fn from_proto(reason: proto::Refusal) -> Self {
        const REASONS: [HandoverRefusal; 14] = [
            HandoverRefusal::Unsupported,
            HandoverRefusal::NotOwner,
            HandoverRefusal::SourceUnavailable,
            HandoverRefusal::SourceChanged,
            HandoverRefusal::Shared,
            HandoverRefusal::StarterNotOwner,
            HandoverRefusal::FolderChanged,
            HandoverRefusal::CommandChanged,
            HandoverRefusal::InvalidRequest,
            HandoverRefusal::TargetUnavailable,
            HandoverRefusal::InputUnavailable,
            HandoverRefusal::AlreadyAttempted,
            HandoverRefusal::Restarting,
            HandoverRefusal::StartFailed,
        ];
        REASONS[reason as usize - 1]
    }
}

impl HandoverError {
    pub(super) fn unexpected(reply: proto::Reply) -> Self {
        match reply {
            proto::Reply::Refused(reason) => Self::Refused(HandoverRefusal::from_proto(reason)),
            proto::Reply::StartUncertain => Self::StartUncertain,
            proto::Reply::Incomplete { bytes_written } => Self::PasteIncomplete { bytes_written },
            _ => Self::Transport(Error::NotAnswered("unexpected checked handover response".into())),
        }
    }
}

impl fmt::Display for HandoverError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => write!(formatter, "checked handover refused: {reason:?}"),
            Self::StartUncertain => formatter.write_str("the destination may have started; do not retry automatically"),
            Self::PasteIncomplete { .. } => formatter.write_str("paste may be incomplete; do not retry"),
            Self::Transport(error) => write!(formatter, "handover result uncertain: {error}"),
        }
    }
}

impl std::error::Error for HandoverError {}
