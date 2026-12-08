//! What a send does after each try, decided apart from
//! doing it: answered, held until the chat moves on, or given up once
//! the chat moved on too often first.

use super::{Stale, Waiting};
use crate::Error;
use crate::chat::Refusal;
use crate::session_chat::outcomes::{NotSent, Said};
use crate::session_chat::work::say::Sealed;
use crate::session_chat::work::seal_again::SealedAgain;

/// How many times a message is sealed again, each after the chat moved
/// on before it was ordered, before the caller is told to try again.
const MOST_TRIES: u32 = 8;

/// What a send's caller is answered.
pub(super) type Answer = Result<Result<Said, NotSent>, Error>;

/// What came of one try at sending.
pub(super) enum Tried {
    /// The caller's answer.
    Done(Answer),
    /// The chat must move on first: sealed again once it has.
    Again,
    /// The machine refused this seal as stale: it is set aside until it is
    /// sealed again in its place, once the chat moved on.
    Stale(Stale),
    /// The last seal waits for this home to take the changes the machine
    /// ordered before it: a try only once it has.
    NotYet,
}

/// What to do with a send after a try.
pub(super) enum Next {
    /// Answer its caller.
    Answer(Waiting, Answer),
    /// Hold it until the chat moves on.
    Hold(Waiting),
    /// The chat moved on too often before it was ordered: let go of the
    /// seal the machine refused as stale, if there is one, and tell the
    /// caller `ChatBusy`.
    Busy(Waiting),
}

/// What `waiting` does after the try that came to `tried`. Only a try
/// the machine refused, or that waited for a commit, counts: one waiting
/// for this home to take what the machine ordered before it doesn't.
pub(super) fn after(mut waiting: Waiting, tried: Tried) -> Next {
    match tried {
        Tried::Done(answer) => return Next::Answer(waiting, answer),
        Tried::NotYet => return Next::Hold(waiting),
        Tried::Stale(stale) => waiting.stale = Some(stale),
        Tried::Again => {}
    }
    waiting.tries += 1;
    match waiting.tries < MOST_TRIES {
        true => Next::Hold(waiting),
        false => Next::Busy(waiting),
    }
}

/// What sealing a message again in place of one refused to be sealed
/// again (`refusal`) comes to: the seal to post, or the try.
pub(super) fn sealed_again(sealed_again: SealedAgain, refusal: Refusal) -> Result<Sealed, Tried> {
    match sealed_again {
        SealedAgain::Sealed(sealed) => Ok(sealed),
        SealedAgain::NotYet => Err(Tried::NotYet),
        // Another client of the home kept it as not sent: its caller is
        // told why, as the machine said it.
        SealedAgain::Settled => Err(Tried::Done(Ok(Err(NotSent::Refused(refusal))))),
    }
}

#[cfg(test)]
mod tests;
