//! Who drives a terminal: people, how control moved, and how an ask to drive ended.

use crate::{Fingerprint, PRIVATE_MOVE_SINCE, TELLS_SINCE, shape};
use serde::{Deserialize, Serialize};

/// The most asks one terminal keeps waiting at once: the
/// next is refused. One per member: asking again while asking changes
/// nothing.
pub const MAX_ASKS: usize = 16;

/// How an ask to drive ended, told to the asker
/// (`ServerMsg::AskEnded`) and to the driver whose card it was
/// (`ServerMsg::AskWithdrawn`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AskOutcome {
    /// They drive now.
    Handed,
    /// The driver said not now (`TurnDown`): `by`, from version 20, in the
    /// other side's shape (`None` from an older daemon).
    TurnedDown {
        #[serde(default, skip_serializing_if = "shape::before_20", deserialize_with = "shape::since_20")]
        by: Option<Person>,
    },
    /// The asker took it back (`CancelAsk`).
    Cancelled,
    /// Someone else drives now, member `to`: the ask is put to them, and
    /// stays (its wait starts again). Not an end.
    Moved { to: u64 },
    /// Nobody answered within `ask_wait` ([`timers`](crate::timers), 120 s).
    Unanswered,
    /// The program ended, the asker detached, left or may no longer
    /// drive, or nobody drives any more (the driver handed back to nobody,
    /// or left).
    Ended,
}

/// The most `Looking` reports the daemon takes from one connection in a
/// second: one past them waits, the latest for each
/// terminal winning, until the second has passed (`looking_period` in
/// [`timers`](crate::timers): a second, shorter in tests).
pub const LOOKING_PER_SECOND: usize = 4;

/// Someone as control news names them: a person, as
/// driving counts people (D26), by the name and fingerprint of the
/// connection that acted, and whether they are the receiving
/// connection's own person, as the daemon decides it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    /// None on the machine's own socket.
    pub fingerprint: Option<Fingerprint>,
    /// The person the receiving connection is (D26): this machine's
    /// owners for an Owner of the machine, else the same key.
    pub you: bool,
}

/// How control of a terminal moved: from whom to whom,
/// and how. The same values a session's history records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlMove {
    /// Who drove before (`None`: nobody).
    pub from: Option<Person>,
    /// Who drives now (`None`: nobody).
    pub to: Option<Person>,
    pub how: ControlHow,
}

/// What moved control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlHow {
    /// `to` took it (`TakeControl`, `AskControl` with nobody driving):
    /// from `from`, an Owner taking, or nobody.
    Took,
    /// `by` handed it to `to` (`GiveControl`): the driver, or an Owner who
    /// didn't drive.
    Handed { by: Person },
    /// `from`, who drove, handed it back (`HandBack`): to who drove before
    /// them, `to`, or nobody.
    HandedBack,
    /// `to`'s first key took it, nobody driving.
    FirstKey,
    /// `to` attached it while nobody drove, and may drive: they drive it.
    Attached,
    /// `from` stopped driving (`ReleaseControl`): nobody drives.
    Released,
    /// `from`'s last window stopped watching it (closed, left, dropped, or
    /// was closed by the daemon): nobody drives.
    DriverLeft,
    /// `from` may no longer drive (their role lowered to Viewer): nobody
    /// drives. Where an Owner's `MemberRole` did it, `owner` is true, and
    /// `by` names that Owner's device only if it is in the session (as the
    /// terminal's `Presence` already names it to every watcher); otherwise
    /// it is `None`: "an owner", no device's name or fingerprint reaching a
    /// member who wasn't shown it. Neither,
    /// when the daemon doesn't know who.
    Lowered { by: Option<Person>, owner: bool },
    /// The program ended: nobody drives.
    Ended,
    /// `by`, an Owner of its session, took it into a private session of
    /// their own: nobody drives. Version 27
    /// ([`PRIVATE_MOVE_SINCE`]): never told to an older peer
    /// ([`ControlHow::since`]).
    TakenPrivate { by: Person },
}

impl ControlHow {
    /// The version that added it: a `ControlMoved` or a history entry with
    /// it is never sent to an older peer.
    pub fn since(&self) -> u32 {
        match self {
            ControlHow::TakenPrivate { .. } => PRIVATE_MOVE_SINCE,
            _ => TELLS_SINCE,
        }
    }
}
