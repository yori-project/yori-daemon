//! Why a chat step didn't happen, as values a caller can branch on.

use crate::binding::BindingError;
use crate::rules::RuleBreak;
use mls_rs::error::{AnyError, MlsError};

/// Why a step didn't happen. Whatever the case, the step handed out
/// nothing for another device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// What came from outside was refused.
    Refused(Refusal),
    /// A proposal is waiting: nothing can be sent until a commit of it is
    /// ordered ([`crate::Chat::commit`]).
    CommitRequired,
    /// A commit of this device's is still waiting to be ordered: take it
    /// back from the relay, or [`crate::Chat::withdraw`] it.
    CommitWaiting,
    /// That device isn't in the chat.
    NotInChat,
    /// The store has no such chat.
    NoSuchChat,
    /// The chat is already open in this home: two copies of one state
    /// would seal with the same keys.
    ChatOpen,
    /// The chat key isn't the one the device's binding names.
    NotThisKey,
    /// An earlier step of this `Chat` couldn't be stored, so it is ahead
    /// of its store and does nothing more: drop it and load the chat
    /// again ([`crate::Home::load`]), then take again what that step
    /// took.
    StoreBehind,
    /// Something beneath the chat failed.
    Failed(Failure),
}

/// What failed beneath a chat. Nothing here is a verdict on what another
/// device sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The OS gave no random numbers for a key.
    NoRandom,
    /// The secret makes no key that can sign.
    UnusableKey,
    /// A history of more pieces than can be numbered.
    HistoryTooLong,
    /// The store failed, in its own words.
    Store(String),
    /// The MLS library failed some other way, in its own words.
    Mls(String),
}

/// Why something from outside was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The bytes aren't what they were given as.
    Malformed,
    /// It belongs to another chat.
    WrongChat,
    /// A key in it isn't bound to a device.
    UnboundKey(BindingError),
    /// It breaks the chat's rules.
    RuleBroken(RuleBreak),
    /// It was made for an epoch that isn't the current one: for a commit,
    /// another was ordered first; for a message at the relay, one the chat
    /// moved past before it came (seal it again), or one still to come.
    StaleEpoch,
    /// This device holds no key that opens it: it was sealed after this
    /// device was removed, too long ago, or was read before.
    Unreadable,
    /// It is this device's own message, which only others can open.
    OwnMessage,
    /// The sender's chat key didn't sign the message: it was changed,
    /// passed off as another's, or its sender has left and another
    /// device has its place.
    BadSignature,
    /// The message's sender is no longer in the chat.
    SenderGone,
    /// The text is over the limit.
    TextTooLong,
    /// The key package isn't from the device that was let in.
    NotTheDeviceLetIn,
    /// A key package is added outside its lifetime: it is over a year
    /// old, or its maker's clock and this one are over an hour apart.
    OutsideLifetime,
    /// The chat's relay isn't the one expected.
    WrongRelay,
    /// The store already holds a chat with the welcome's id. A welcome
    /// never takes the place of a stored chat: one this home was removed
    /// from is deleted from the store first, by the caller.
    ChatAlreadyStored,
    /// A piece of history wasn't sealed by a device in the chat, or not
    /// for this device.
    SealerNotInChat,
    /// A piece of history was sealed by another device than the one
    /// expected: the one that added this device.
    NotTheSealerExpected,
    /// The piece of history was taken before.
    PieceRepeated,
    /// A piece of history doesn't fit: its number is past its total, it
    /// is of a later epoch than this device's, or it disagrees with the
    /// pieces before it about how many there are.
    PieceMisplaced,
    /// A change to the chat that was sealed, so no relay could check or
    /// order it.
    SealedChange,
    /// The chat's id is longer than a chat's ([`crate::MAX_CHAT_ID`]):
    /// no chat of this crate's has one, and a caller names things by it.
    IdTooLong,
    /// It isn't valid MLS for this chat's state, in the library's words.
    Invalid(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Refused(refusal) => write!(f, "refused: {refusal}"),
            Error::CommitRequired => f.write_str("a change to the chat is waiting to be committed"),
            Error::CommitWaiting => f.write_str("a commit is still waiting to be ordered"),
            Error::NotInChat => f.write_str("that device isn't in the chat"),
            Error::NoSuchChat => f.write_str("no such chat is stored"),
            Error::ChatOpen => f.write_str("the chat is already open"),
            Error::NotThisKey => f.write_str("the binding names another chat key"),
            Error::StoreBehind => f.write_str("the chat is ahead of its store: load it again"),
            Error::Failed(failure) => write!(f, "{failure}"),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NoRandom => f.write_str("the OS gave no random numbers for a key"),
            Failure::UnusableKey => f.write_str("the secret makes no key that can sign"),
            Failure::HistoryTooLong => f.write_str("the history is too long to pass on"),
            Failure::Store(why) => write!(f, "the chat store failed: {why}"),
            Failure::Mls(why) => f.write_str(why),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::UnboundKey(why) => write!(f, "{why}"),
            Refusal::RuleBroken(why) => write!(f, "{why}"),
            Refusal::Invalid(why) => f.write_str(why),
            other => {
                let words = other.of_a_message().or(other.of_a_change()).or(other.of_history());
                f.write_str(words.unwrap_or("refused"))
            }
        }
    }
}

impl Refusal {
    /// The words of a refusal of something read: a message, or any bytes.
    fn of_a_message(&self) -> Option<&'static str> {
        Some(match self {
            Refusal::Malformed => "the bytes aren't what they were given as",
            Refusal::WrongChat => "it belongs to another chat",
            Refusal::StaleEpoch => "it was made for an earlier state of the chat",
            Refusal::Unreadable => "this device holds no key that opens it",
            Refusal::OwnMessage => "it is this device's own message",
            Refusal::BadSignature => "the chat key did not sign this message",
            Refusal::SenderGone => "its sender is no longer in the chat",
            Refusal::TextTooLong => "a message is at most 4 KiB",
            _ => return None,
        })
    }

    /// The words of a refusal of a change to who is in a chat.
    fn of_a_change(&self) -> Option<&'static str> {
        Some(match self {
            Refusal::NotTheDeviceLetIn => "the key package isn't from the device that was let in",
            Refusal::OutsideLifetime => "the key package is outside its lifetime",
            Refusal::WrongRelay => "the chat's relay isn't the one expected",
            Refusal::ChatAlreadyStored => "a chat with that id is already stored",
            Refusal::SealedChange => "a change to the chat must not be sealed",
            Refusal::IdTooLong => "the chat's id is too long",
            _ => return None,
        })
    }

    /// The words of a refusal of a piece of history.
    fn of_history(&self) -> Option<&'static str> {
        Some(match self {
            Refusal::SealerNotInChat => "no device in the chat sealed this history for this device",
            Refusal::NotTheSealerExpected => "the history isn't from the device that added this one",
            Refusal::PieceRepeated => "that piece of history was taken before",
            Refusal::PieceMisplaced => "the piece of history doesn't fit the others",
            _ => return None,
        })
    }
}

impl std::error::Error for Error {}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Error {
        Error::Refused(refusal)
    }
}

/// The library failing at something that is no verdict on anyone.
pub(crate) fn mls_failed(why: impl std::fmt::Display) -> Error {
    Error::Failed(Failure::Mls(why.to_string()))
}

pub(crate) fn store_failed(why: impl std::fmt::Display) -> Error {
    Error::Failed(Failure::Store(why.to_string()))
}

/// Why the library refused something another device made.
pub(crate) fn refused(error: MlsError) -> Error {
    known(error).unwrap_or_else(|other| Error::Refused(Refusal::Invalid(other.to_string())))
}

/// Why the library failed at something this device did.
pub(crate) fn failed(error: MlsError) -> Error {
    known(error).unwrap_or_else(mls_failed)
}

/// The library's errors this crate has a case for.
fn known(error: MlsError) -> Result<Error, MlsError> {
    match error {
        MlsError::IdentityProviderError(inner) => our_own::<BindingError>(&inner)
            .map(|why| Refusal::UnboundKey(why).into())
            .ok_or(MlsError::IdentityProviderError(inner)),
        MlsError::MlsRulesError(inner) => our_own::<RuleBreak>(&inner)
            .map(|why| Refusal::RuleBroken(why).into())
            .ok_or(MlsError::MlsRulesError(inner)),
        MlsError::GroupStorageError(inner) | MlsError::KeyPackageRepoError(inner) => Ok(store_failed(inner)),
        MlsError::CommitRequired => Ok(Error::CommitRequired),
        MlsError::ExistingPendingCommit => Ok(Error::CommitWaiting),
        MlsError::GroupNotFound => Ok(Error::NoSuchChat),
        other => known_refusal(other).map(Error::Refused),
    }
}

fn known_refusal(error: MlsError) -> Result<Refusal, MlsError> {
    match error {
        MlsError::InvalidEpoch => Ok(Refusal::StaleEpoch),
        MlsError::EpochNotFound | MlsError::KeyMissing(_) => Ok(Refusal::Unreadable),
        MlsError::CantProcessMessageFromSelf => Ok(Refusal::OwnMessage),
        MlsError::GroupIdMismatch => Ok(Refusal::WrongChat),
        MlsError::MemberNotFound => Ok(Refusal::SenderGone),
        MlsError::InvalidLifetime { .. } => Ok(Refusal::OutsideLifetime),
        other => Err(other),
    }
}

/// The error one of this crate's own checks gave the library, which hands
/// it back wrapped.
fn our_own<E: std::error::Error + Clone + 'static>(inner: &AnyError) -> Option<E> {
    inner.inner_dyn_error().downcast_ref::<E>().cloned()
}
