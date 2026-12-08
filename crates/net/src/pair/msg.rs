//! The messages on a `yori-pair` connection's stream, and their encoding.

use super::{MAX_MESSAGE, Nonce};
use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

/// What a `yori-pair` connection is for. Each later use (joining with a
/// key code) adds its own variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    /// Pair the dialer as an owner of the accepter's machine; with `both`,
    /// the accepter as an owner of the dialer's too.
    Pair { both: bool },
    /// Join a session with a key code, whose 16-bit
    /// tag is `tag` ([`crate::code::KeyCode::tag`]). The accepter answers
    /// `Salt`, the dialer `Proof`; then `Welcome` only if the proof opens a
    /// live invite that someone waits to confirm.
    Join { tag: u16 },
}

/// The dialer's first message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`VERSION`].
    pub version: u32,
    pub purpose: Purpose,
    /// What the dialer calls itself: a label the other side may make its own.
    pub name: String,
    /// The user it runs as (`matt`), for the other side to say what it lets in.
    pub user: String,
    /// Where it may be dialed, for an accepter that will dial it back
    /// (`both`): may be none.
    pub addresses: Vec<String>,
}

/// The accepter's answer to a [`Hello`] it goes ahead with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub name: String,
    pub user: String,
    /// Where it may be dialed, besides the address the dialer used: may be
    /// none.
    pub addresses: Vec<String>,
}

/// A message on a `yori-pair` connection's stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Msg {
    /// Dialer, first.
    Hello(Hello),
    /// Accepter, answering `Hello`.
    Welcome(Welcome),
    /// Dialer: the commitment to its nonce (step 2).
    Commit([u8; 32]),
    /// Accepter: its nonce (step 3).
    Nonce(Nonce),
    /// Dialer: its nonce, revealed (step 4).
    Reveal(Nonce),
    /// Either side, once: its person's answer to "does the other screen
    /// show the same code?".
    Confirm(bool),
    /// Accepter: it recorded what was agreed (the pairing is done), and
    /// the device that let the dialer in: the key of the connection that
    /// opened the window (this machine's own key on its own socket).
    Paired { let_in_by: [u8; 32] },
    /// Either side: it stops here, saying why; nothing is recorded.
    Refused(String),
    /// Accepter, for a join: the salt of the invite whose code has the tag
    /// the dialer named (one that stands in for it, the same each time,
    /// when none has), for its proof.
    Salt([u8; 16]),
    /// Dialer, for a join: its proof that it knows the code
    /// ([`crate::code::proof`]), bound to this TLS session.
    Proof([u8; 32]),
    /// Accepter, for a join: it recorded the dialer as a member of
    /// `session` (called `session_name`) with `role`, let in by the device
    /// whose yes confirmed the join (this machine's own key on its own
    /// socket).
    Joined { session: u64, session_name: String, role: crate::trust::TrustRole, let_in_by: [u8; 32] },
    /// A pairing's dialer, right after `Hello`, and the accepter, right
    /// after `Welcome`: its home relay ([`home_relay`]).
    HomeRelay(Option<crate::relay::RelayAddress>),
    /// Dialer, for a pairing `both` ways, right after its `HomeRelay`: the
    /// device that asked for the dial (the client whose `PairDial` started
    /// it, or this machine's own key on its own socket), which lets the
    /// accepter in there. The accepter keeps it only once both people said
    /// yes.
    LetInBy([u8; 32]),
}

impl Msg {
    /// What it is, for a refusal: never what it holds.
    pub fn kind(&self) -> &'static str {
        match self {
            Msg::Hello(_) => "Hello",
            Msg::Welcome(_) => "Welcome",
            Msg::Commit(_) => "Commit",
            Msg::Nonce(_) => "Nonce",
            Msg::Reveal(_) => "Reveal",
            Msg::Confirm(_) => "Confirm",
            Msg::Salt(_) => "Salt",
            Msg::Proof(_) => "Proof",
            Msg::Paired { .. } => "Paired",
            Msg::Joined { .. } => "Joined",
            Msg::HomeRelay(_) => "HomeRelay",
            Msg::LetInBy(_) => "LetInBy",
            Msg::Refused(_) => "Refused",
        }
    }

    /// Encoded, at most [`MAX_MESSAGE`] bytes.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = postcard::to_stdvec(self).context("encoding a pairing message")?;
        if bytes.len() > MAX_MESSAGE {
            bail!("a pairing message of {} bytes is over {MAX_MESSAGE}", bytes.len());
        }
        Ok(bytes)
    }

    /// One message, exactly: nothing left over, at most [`MAX_MESSAGE`].
    pub fn decode(bytes: &[u8]) -> Result<Msg> {
        if bytes.len() > MAX_MESSAGE {
            bail!("a pairing message of {} bytes is over {MAX_MESSAGE}", bytes.len());
        }
        let (msg, rest) =
            postcard::take_from_bytes::<Msg>(bytes).map_err(|_| anyhow!("an unreadable pairing message"))?;
        if !rest.is_empty() {
            bail!("an unreadable pairing message ({} bytes left over)", rest.len());
        }
        Ok(msg)
    }
}
