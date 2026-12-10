//! The short authentication string: the exchange on a
//! `yori-pair` connection that makes a man in the middle show, as two
//! screens showing different six-digit codes. Pairing and joining
//! with a key code both run it; this module decides nothing about
//! what either grants.
//!
//! **The exchange**, between the **dialer** (the TLS client) and the
//! **accepter** (the TLS server), once TLS has proved each side's device
//! key to the other ([`crate::tls`]):
//!
//! 1. Both take [`EXPORTED`] bytes from their TLS session (RFC 5705 / 8446
//!    exporter, label [`EXPORTER_LABEL`], no context). A man in the middle
//!    holds two TLS sessions, one with each side, and each has its own
//!    exported value: he can't make them equal.
//! 2. The dialer picks a fresh random 32-byte nonce `nD` and sends only its
//!    commitment, `Commit(SHA-256(COMMIT_LABEL ‖ 0 ‖ D ‖ A ‖ E ‖ nD))`
//!    (`D`, `A`: the dialer's and the accepter's keys, 32 bytes each, as
//!    TLS proved them; `E`: the exported value).
//! 3. The accepter picks its own fresh `nA` and sends it: `Nonce(nA)`.
//! 4. The dialer reveals: `Reveal(nD)`. The accepter checks it against the
//!    commitment and refuses the exchange if it doesn't match.
//! 5. Each side computes the code: the first 8 bytes of
//!    `SHA-256(CODE_LABEL ‖ 0 ‖ D ‖ A ‖ E ‖ nD ‖ nA)`, read as a big-endian
//!    number, modulo 1 000 000: six digits, shown `482 · 913`.
//!
//! Every field is fixed-length, so the hashed bytes read only one way. The
//! dialer is bound to `nD` before it sees `nA`, and the accepter picks `nA`
//! without knowing `nD`, so neither side, and nobody between them, can steer
//! the code: two sessions that aren't the same TLS session (a man in the
//! middle's) show the same code with a chance of one in a million.
//!
//! **Replay**: a commitment names the session's keys and exported value, so
//! one recorded from another session never matches a reveal in this one,
//! and both nonces are fresh each time. **Reflection**: the dialer and the
//! accepter send different messages (a `Commit` is never taken where a
//! `Nonce` is due), each side hashes the keys in the same order (dialer
//! first), and a session whose two keys are the same key is refused
//! ([`Session::new`]): a machine never pairs with itself.
//!
//! The messages are [`Msg`], each in a frame of a big-endian `u32` length
//! and at most [`MAX_MESSAGE`] bytes, on the connection's one stream
//! ([`Wire`]), encoded in the protocol major its name settled: major 1's
//! envelope on `yori-pair/1`, or legacy's pairing version 3, as 0.1.1
//! says it, on `yori-pair`. Only SHA-256 (`sha2`), the TLS
//! exporter (rustls) and the OS's random numbers are used: no primitive of
//! our own. The nonces and the code are [`Secret`](crate::secret::Secret)s: never formatted,
//! never logged; a code is shown only by [`Code::shown`].

mod answer;
mod home_relay;
mod m1;
mod msg;
mod refusal;
mod session;
mod wire;

pub use answer::Answer;
pub use msg::{Hello, Msg, Purpose, Welcome};
pub use session::{Code, Nonce, Session, Side, code, commitment, nonce};
pub use wire::{Unreadable, Wire};

use anyhow::{Result, anyhow, bail};
use std::time::Duration;
use yori_proto::major::Major;

/// The label the exported value is taken with (RFC 8446, 7.5).
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-yori-pair";

/// How many bytes are exported from each TLS session.
pub const EXPORTED: usize = 32;

/// The commitment's hash starts with this, then a NUL.
pub const COMMIT_LABEL: &[u8] = b"yori pairing commitment";

/// The code's hash starts with this, then a NUL.
pub const CODE_LABEL: &[u8] = b"yori pairing code";

/// The longest message, encoded.
pub const MAX_MESSAGE: usize = 4096;

/// The most capabilities a hello or a welcome lists: few and short, so
/// the message fits its frame.
pub const MAX_CAPABILITIES: usize = 16;

/// The most bytes of one capability's name.
pub const MAX_CAPABILITY: usize = 32;

/// The major pairing is said in on `conn`, as its name settled it: none
/// on a connection that settled `yori-majors`, which carries no pairing.
pub fn major_of(conn: &crate::quic::Connection) -> Result<Major> {
    conn.major().ok_or_else(|| anyhow!("the connection agreed on no protocol major, so it can't carry a pairing"))
}

/// What this build can do in pairing beyond what major 1 began with, as
/// its hello and its welcome list it: nothing, so none.
pub fn own_capabilities() -> Vec<String> {
    Vec::new()
}

/// How long each side waits for the other's next message:
/// 10 s ([`yori_proto::timers`]).
pub fn message_time() -> Duration {
    yori_proto::timers::get().pair_message_time
}

/// How long the people have to compare the codes and answer: 120 s
/// ([`yori_proto::timers`]).
pub fn people_time() -> Duration {
    yori_proto::timers::get().pair_answer_time
}

/// What a machine refuses a `yori-pair` connection with when no pairing
/// window is open and no invite is live there, in the dialer's words
/// ([`refusal`]): it is refused before anything is read from it, so it may
/// be a join as well as a pairing ([`crate::join`] says it to a joiner in
/// invite words).
pub const NO_WINDOW: &str = "nobody is pairing with that machine now: run `yori pair` on it first";

/// What a pairing window refuses a join with: no invite is live there, so
/// the join's key code lets nobody in ([`crate::join`] says so to a joiner
/// in invite words).
pub const JOIN_AT_WINDOW: &str = "this is a pairing window: a join with a key code goes to an invite";

/// How an exchange or a confirmation ended without agreement: what each
/// person is told. Nothing is recorded on either side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unpaired {
    /// This side's person said no.
    No,
    /// The other side's person said no.
    TheySaidNo,
    /// The people didn't answer in time ([`people_time`]).
    NotInTime,
    /// The other side refused, saying why (made safe to show:
    /// [`crate::name::peer_text`]).
    Refused(String),
    /// The other side stopped answering, broke the protocol, or hung up.
    Broken(String),
    /// The dialer said yes, and the accepter (who decides) never said how
    /// it ended: it may have recorded the pairing. Only the dialer ends so.
    Unknown(String),
    /// This side gave the confirmation up without answering ([`Answer`]):
    /// its caller tells the other end why.
    GaveUp,
}

impl std::fmt::Display for Unpaired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unpaired::No | Unpaired::TheySaidNo => f.write_str("the codes didn't match: nothing was paired"),
            Unpaired::NotInTime => f.write_str("the codes weren't confirmed in time: nothing was paired"),
            Unpaired::Refused(why) => write!(f, "{why}: nothing was paired"),
            Unpaired::Broken(why) => write!(f, "{why}: nothing was paired"),
            Unpaired::Unknown(why) => write!(
                f,
                "the other machine never said whether it paired ({why}): check `yori trust ls` on it, and pair \
                 again if it doesn't list this machine"
            ),
            Unpaired::GaveUp => f.write_str("this side gave the pairing up: nothing was paired"),
        }
    }
}

impl std::error::Error for Unpaired {}

/// Run the exchange (steps 2 to 5) as `side`, after any opening messages
/// (`Hello`, `Welcome`): the code this side shows. An accepter that finds
/// the reveal doesn't match the commitment refuses, telling the other end.
pub async fn exchange(side: Side, session: &Session, wire: &mut Wire) -> Result<Code> {
    match side {
        Side::Dialer => {
            let mine = nonce()?;
            wire.send(&Msg::Commit(commitment(session, &mine))).await?;
            let theirs = wire
                .expect("Nonce", |m| match m {
                    Msg::Nonce(n) => Ok(n),
                    other => Err(other),
                })
                .await?;
            wire.send(&Msg::Reveal(mine.clone())).await?;
            Ok(code(session, &mine, &theirs))
        }
        Side::Accepter => {
            let committed = wire
                .expect("Commit", |m| match m {
                    Msg::Commit(c) => Ok(c),
                    other => Err(other),
                })
                .await?;
            let mine = nonce()?;
            wire.send(&Msg::Nonce(mine.clone())).await?;
            let revealed = wire
                .expect("Reveal", |m| match m {
                    Msg::Reveal(n) => Ok(n),
                    other => Err(other),
                })
                .await?;
            if commitment(session, &revealed) != committed {
                wire.refuse("the nonce this machine revealed doesn't match what it committed to").await;
                bail!("the other end's nonce doesn't match what it committed to");
            }
            Ok(code(session, &revealed, &mine))
        }
    }
}

/// The confirmation: both people answer "does the other
/// screen show the same code?". This side's answer comes from `mine` and
/// is sent to the other end at once; the other end's comes as `Confirm`.
/// `they_said_yes` is called when the other end says yes first, so this
/// side's screen can say so. Done once both said yes; otherwise how it
/// ended, which the other end is told (a `Confirm(false)` for a no, a
/// `Refused` for the time running out), but for this side giving up
/// ([`Answer::GaveUp`]), which its caller tells.
///
/// **Only the accepter decides the time** (it is the side that records):
/// it gives the people `within` from when it is called, which is once its
/// code was shown. The dialer gives its own person `within` too, but once
/// it has said yes it never gives up on its own: it waits for the
/// accepter's word for `within` and [`message_time`] more, and if none
/// comes (nor if the connection ends), how it ended is unknown
/// ([`Unpaired::Unknown`]), never "nothing was paired", since the accepter
/// may have recorded it.
pub async fn confirm<A: Into<Answer>>(
    side: Side,
    wire: &mut Wire,
    mine: impl Future<Output = A>,
    within: Duration,
    mut they_said_yes: impl FnMut(),
) -> std::result::Result<(), Unpaired> {
    // The people's time on this side, and how long a dialer that said yes
    // waits for the accepter's word.
    let people = tokio::time::Instant::now() + within;
    let word = people + message_time();
    let mut mine = std::pin::pin!(mine);
    let (mut said, mut heard) = (None::<bool>, None::<bool>);
    loop {
        match (said, heard) {
            (Some(true), Some(true)) => return Ok(()),
            (Some(false), _) => return Err(Unpaired::No),
            (_, Some(false)) => return Err(Unpaired::TheySaidNo),
            _ => {}
        }
        // A dialer that said yes waits only for the accepter's word.
        let committed = side == Side::Dialer && said == Some(true);
        let deadline = if committed { word } else { people };
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::select! {
            answer = &mut mine, if said.is_none() => {
                let Answer::Said(answer) = answer.into() else { return Err(Unpaired::GaveUp) };
                said = Some(answer);
                if let Err(e) = wire.send(&Msg::Confirm(answer)).await {
                    // A no needn't reach them: nothing is recorded either way.
                    if answer {
                        return Err(match side {
                            Side::Dialer => Unpaired::Unknown(format!("{e:#}")),
                            Side::Accepter => Unpaired::Broken(format!("{e:#}")),
                        });
                    }
                }
            }
            msg = wire.recv_within(left), if heard.is_none() => match msg {
                Ok(Msg::Confirm(yes)) => {
                    heard = Some(yes);
                    if yes && said.is_none() {
                        they_said_yes();
                    }
                }
                Ok(Msg::Refused(why)) => return Err(Unpaired::Refused(crate::name::peer_text(&why))),
                Ok(other) => return Err(Unpaired::Broken(wire.refuse_unexpected(&other, "Confirm").await.to_string())),
                Err(e) if committed => return Err(Unpaired::Unknown(format!("{e:#}"))),
                Err(_) if tokio::time::Instant::now() >= deadline => {
                    wire.refuse("the codes weren't confirmed in time").await;
                    return Err(Unpaired::NotInTime);
                }
                Err(e) => return Err(Unpaired::Broken(format!("{e:#}"))),
            },
            // The other end has answered and this side's person hasn't:
            // their time is up (the accepter is told, and records nothing).
            _ = tokio::time::sleep_until(people), if heard.is_some() && said.is_none() => {
                wire.refuse("the codes weren't confirmed in time").await;
                return Err(Unpaired::NotInTime);
            }
        }
    }
}

#[cfg(test)]
mod tests;
