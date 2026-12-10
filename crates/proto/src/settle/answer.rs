//! A daemon's answer to a preamble: the major chosen, or a refusal.

use super::MAGIC;
use crate::major::{Majors, Meeting, SPOKEN, Side};
use anyhow::{Result, bail};
use tokio::io::{AsyncRead, AsyncReadExt as _};

/// The most bytes of words a refusal carries.
pub const MAX_REFUSAL: usize = 1024;

/// A daemon's answer to a preamble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The major chosen, never 0: that major's frames begin.
    Chosen(u8),
    /// Refused, in words saying which side to update; the connection
    /// then closes.
    Refused(String),
}

/// Who answers a preamble and who wrote it, for a refusal's words.
pub struct Parties {
    /// The side that answers, `the daemon`.
    pub listener: &'static str,
    /// The side that wrote the preamble, as the refusal names it to that
    /// side's person, `this client`.
    pub connector: &'static str,
    /// What the listener speaks: the major it chooses is the highest of
    /// these the preamble offers, and its refusal says them.
    pub speaks: Majors,
}

/// A client's preamble to this build's daemon.
pub const CLIENT_TO_DAEMON: Parties = Parties { listener: "the daemon", connector: "this client", speaks: SPOKEN };

/// What this build's daemon answers a client's preamble offering
/// `offered` ([`answer_between`]).
pub fn answer_to(offered: Majors) -> Answer {
    answer_between(&CLIENT_TO_DAEMON, offered)
}

/// What `parties.listener`, of this build, answers a preamble offering
/// `offered`: the highest major both speak (an offer never holds
/// legacy's), or a refusal naming the side to update. An offer that starts at legacy's 0 or whose
/// lowest is past its highest is malformed, and refused so.
pub fn answer_between(parties: &Parties, offered: Majors) -> Answer {
    let Parties { listener, connector, speaks } = parties;
    if offered.lowest == 0 || offered.lowest > offered.highest {
        return Answer::Refused(format!(
            "{connector}'s preamble is malformed: it offers majors {} to {}",
            offered.lowest, offered.highest
        ));
    }
    let update = match speaks.meet(offered) {
        Meeting::Shared(major) => return Answer::Chosen(major),
        Meeting::Update(Side::This) => listener,
        Meeting::Update(Side::Other) => connector,
    };
    Answer::Refused(format!("{listener} speaks {speaks} and {connector} {offered}: update {update}"))
}

/// `answer` as its bytes: [`MAGIC`], then the major chosen; or
/// [`MAGIC`], a zero byte, a big-endian `u16` length and the words, cut
/// to [`MAX_REFUSAL`] bytes at a character's edge.
pub fn encode_answer(answer: &Answer) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    match answer {
        Answer::Chosen(major) => bytes.push(*major),
        Answer::Refused(why) => {
            let mut end = why.len().min(MAX_REFUSAL);
            while !why.is_char_boundary(end) {
                end -= 1;
            }
            bytes.push(0);
            bytes.extend((end as u16).to_be_bytes());
            bytes.extend(&why.as_bytes()[..end]);
        }
    }
    bytes
}

/// What a client heard after its preamble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// A daemon of this flow answered.
    Answer(Answer),
    /// Bytes that don't begin with [`MAGIC`], or none (the end, a reset):
    /// a daemon of 0.1.1, which refused the preamble from its four bytes
    /// or wrote a legacy refusal before reading anything.
    NotAnAnswer,
}

/// Read a daemon's answer to a preamble from `r`. Past [`MAGIC`] a
/// daemon of this flow owes the rest: one that ends there, or sends
/// words that aren't UTF-8 or are too long, is an error.
pub async fn read_answer<R: AsyncRead + Unpin>(r: &mut R) -> Result<Heard> {
    let mut magic = [0u8; MAGIC.len()];
    if r.read_exact(&mut magic).await.is_err() || magic != MAGIC {
        return Ok(Heard::NotAnAnswer);
    }
    let major = r.read_u8().await?;
    if major != 0 {
        return Ok(Heard::Answer(Answer::Chosen(major)));
    }
    let length = usize::from(r.read_u16().await?);
    if length > MAX_REFUSAL {
        bail!("a refusal of {length} bytes is past the most, {MAX_REFUSAL}");
    }
    let mut words = vec![0u8; length];
    r.read_exact(&mut words).await?;
    let why = String::from_utf8(words).map_err(|_| anyhow::anyhow!("a refusal that isn't UTF-8"))?;
    Ok(Heard::Answer(Answer::Refused(why)))
}
