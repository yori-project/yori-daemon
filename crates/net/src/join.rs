//! Joining with a key code, on the `yori-pair` ALPNs (`yori-pair/1`, then
//! legacy's), with the pairing exchange ([`crate::pair`], which both share).
//!
//! The joiner doesn't know the inviting machine's key, so it dials whatever
//! answers at the address it was given (`yori join <code> --at <address>`)
//! and TLS proves that machine's key to it, and its own to the machine.
//! Then, on the connection's one stream ([`Wire`]):
//!
//! 1. The joiner sends `Hello` with [`Purpose::Join`]: the code's 16-bit
//!    tag, and the name it offers. Nothing else of it: its `user` is sent
//!    blank, as the machine's is, until both people have confirmed.
//! 2. The machine answers `Salt`: that invite's salt (a stand-in, the same
//!    each time, if no live invite's code has the tag), and the joiner
//!    sends `Proof`: a [`proof`](crate::code::proof) that it knows the
//!    code, bound to this TLS session. The machine checks it in constant
//!    time; a code that is wrong, expired, used up or taken away is
//!    refused the same way ([`WRONG_CODE`]), with nothing recorded. So is
//!    one with nobody waiting to confirm it, and every attempt past the
//!    guessing limits. A machine with no live invite at all takes the
//!    connection for a pairing and refuses it as one; the joiner says
//!    that as [`WRONG_CODE`] too.
//!
//!    Whoever the joiner reaches can test codes against the proof offline
//!    (it holds the TLS session's exported value and the salt): a code is
//!    treated as revealed to whoever answers, and the six digits both
//!    people compare are what keep someone who learned it out.
//! 3. Otherwise it answers `Welcome`, and the two run the pairing exchange:
//!    each side shows the same six digits unless a machine is in the middle.
//! 4. The person who invited is asked, on their own screen, whether the
//!    joiner's screen shows the same code; the joiner is asked the same.
//!    Both answers cross as `Confirm`, and both must say yes.
//! 5. The machine records the joiner as a member with the invite's role,
//!    uses the invite up, and answers `Joined`; or it answers `Refused`,
//!    and nothing is recorded.

use crate::code::{KeyCode, proof};
use crate::key::PublicKey;
use crate::name::peer_text;
use crate::pair::{self, Code, Hello, Msg, Purpose, Session, Side, Unpaired, Wire};
use crate::quic::{ALPN_PAIR, Connection, Dialer, Ended, Through};
use crate::relay::RelayAddress;
use crate::tls::Expect;
use crate::trust::TrustRole;
use anyhow::{Result, bail};
use std::time::Duration;

/// What a code that is wrong, expired, used up or taken away is refused
/// with: one reason for all of them, so a refusal tells a guesser nothing.
/// Within [`crate::name::MAX_PEER_TEXT`], so a joiner reads it whole.
pub const WRONG_CODE: &str = "that key code doesn't open anything here: it is mistyped, it expired (after 10 minutes \
                              unless the invite said otherwise), it was used already or taken away: ask whoever \
                              invited you for a new one";

/// The longest name a joiner may offer.
pub const MAX_NAME: usize = 64;

/// A joiner's connection to the machine it joins, once the machine took its
/// proof and the code exchange has run ([`Joining::begin`]).
pub struct Joining {
    conn: Connection,
    wire: Wire,
    code: Code,
    /// What the machine calls itself.
    machine: String,
    /// The machine's home relay, as it told it: none when it uses none.
    relay: Option<RelayAddress>,
}

/// Where a joiner reaches the machine it joins.
#[derive(Clone, Copy)]
enum Reach<'a> {
    /// At these addresses, where only `expect` may answer.
    At { addresses: &'a [String], expect: Expect },
    /// Through the relay of a `y1:` address, where only its key may.
    Through(&'a Through),
}

impl Reach<'_> {
    /// Dial it on `yori-pair`: at its addresses named "the machine" until
    /// it says its name, and through a relay named by its key, since the
    /// dial names the addresses or relay beside the name, and `shown`
    /// would name them twice.
    async fn dial(self, dialer: &Dialer) -> std::result::Result<Connection, crate::quic::DialError> {
        match self {
            Reach::At { addresses, expect } => {
                let dialed = dialer.dial("the machine", addresses, expect, ALPN_PAIR).await;
                dialed.map_err(|e| e.at(&addresses.join(", ")))
            }
            Reach::Through(through) => dialer.dial_through(&through.machine_by_key(), &[], through, ALPN_PAIR).await,
        }
    }

    /// The machine, as messages name it before it has said its name.
    fn shown(&self) -> String {
        match self {
            Reach::At { addresses, .. } => format!("the machine at {}", addresses.join(", ")),
            Reach::Through(through) => format!("the machine at the relay {}", through.relay.host()),
        }
    }
}

/// What joining gave: the machine, as the joiner records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    /// What the machine calls itself.
    pub machine: String,
    pub key: PublicKey,
    pub session: u64,
    pub session_name: String,
    pub role: TrustRole,
    /// The machine's home relay, as it told it.
    pub relay: Option<RelayAddress>,
    /// The device whose yes let this home in there, as the machine named it:
    /// handed to this home's daemon with the machine's record, to keep.
    pub let_in_by: [u8; 32],
}

impl Joining {
    /// Dial `at` (the addresses one machine is reached at) on `yori-pair`
    /// with `dialer`'s key, accepting whatever key answers (TLS proves it;
    /// the people's comparison decides), prove the key code `code` as
    /// `name`, and run the code exchange. Refused with the machine's reason
    /// if it doesn't take the code.
    pub async fn begin(dialer: &Dialer, at: &[String], code: &KeyCode, name: &str) -> Result<Joining> {
        Joining::begin_expecting(dialer, at, code, name, Expect::Any).await
    }

    /// As [`Joining::begin`], refusing in the handshake any key but
    /// `expect` (a machine found nearby: the fingerprint it announced).
    pub async fn begin_expecting(
        dialer: &Dialer,
        at: &[String],
        code: &KeyCode,
        name: &str,
        expect: Expect,
    ) -> Result<Joining> {
        Joining::reach(dialer, Reach::At { addresses: at, expect }, code, name).await.map_err(in_invite_words)
    }

    /// As [`Joining::begin`], through the relay of a `y1:` address, refusing in
    /// the handshake any key but the one it names: the key is where to dial,
    /// and the people's comparison still decides.
    pub async fn begin_through(dialer: &Dialer, through: &Through, code: &KeyCode, name: &str) -> Result<Joining> {
        Joining::reach(dialer, Reach::Through(through), code, name).await.map_err(in_invite_words)
    }

    async fn reach(dialer: &Dialer, reach: Reach<'_>, code: &KeyCode, name: &str) -> Result<Joining> {
        let shown = reach.shown();
        let conn = reach.dial(dialer).await?;
        let (send, recv) = match conn.open_stream().await {
            Ok(s) => s,
            Err(e) => bail!("{}", refusal(&conn).await.unwrap_or_else(|| format!("{e:#}"))),
        };
        let mut wire = Wire::new(pair::major_of(&conn)?, recv, send);
        let exported = conn.export(crate::code::EXPORTER_LABEL)?;
        // No user's name before both people have confirmed: only the name
        // offered to be shown by.
        let hello = Hello {
            purpose: Purpose::Join { tag: code.tag() },
            name: name.to_string(),
            user: String::new(),
            addresses: Vec::new(),
            capabilities: pair::own_capabilities(),
        };
        if let Err(e) = wire.send(&Msg::Hello(hello)).await {
            bail!("{}", refusal(&conn).await.unwrap_or_else(|| format!("{e:#}")));
        }
        let salt = match wire.recv().await {
            Ok(Msg::Salt(s)) => crate::code::Salt(s),
            Ok(Msg::Refused(why)) => bail!("{}", peer_text(&why)),
            Ok(other) => bail!("{shown} sent {} where Salt was due", other.kind()),
            Err(e) => bail!("{}", refusal(&conn).await.unwrap_or_else(|| format!("{e:#}"))),
        };
        let proved = Msg::Proof(proof(exported.expose(), &code.verifier(&salt)));
        if let Err(e) = wire.send(&proved).await {
            bail!("{}", refusal(&conn).await.unwrap_or_else(|| format!("{e:#}")));
        }
        let (welcome, relay) = match welcomed(&mut wire, &shown).await {
            Ok(welcomed) => welcomed,
            Err(NotWelcomed::Said(why)) => bail!("{why}"),
            Err(NotWelcomed::Broken(e)) => bail!("{}", refusal(&conn).await.unwrap_or_else(|| format!("{e:#}"))),
        };
        let session = Session::of(&conn, Side::Dialer, dialer.public())?;
        let code = match pair::exchange(Side::Dialer, &session, &mut wire).await {
            Ok(code) => code,
            Err(e) => bail!("{}", unjoined(&e)),
        };
        Ok(Joining { conn, wire, code, machine: peer_text(&welcome.name), relay })
    }

    /// The key the machine joined proved it holds.
    pub fn machine_key(&self) -> PublicKey {
        self.conn.peer()
    }

    /// Where the machine joined answered, when it answered at an address
    /// of its own: through a relay it has none to record.
    pub fn address(&self) -> Option<String> {
        self.conn.remote().address().map(|at| at.to_string())
    }

    /// What the machine joined calls itself.
    pub fn machine_name(&self) -> &str {
        &self.machine
    }

    /// The six digits the person joining compares with the inviter's
    /// screen: the same on both unless a machine is in the middle.
    pub fn code(&self) -> &Code {
        &self.code
    }

    /// Say whether the person joining sees the same code as the inviter
    /// (`yes`), and wait (as long as the people have) for the inviter's
    /// answer and the machine's: joined, or refused saying why (nothing
    /// recorded).
    pub async fn confirm(mut self, yes: bool) -> Result<Joined> {
        // The machine joined decides the time; this side waits for its word.
        let agreed = pair::confirm(Side::Dialer, &mut self.wire, async { yes }, pair::people_time(), || {}).await;
        if let Err(e) = agreed {
            self.conn.close();
            bail!("{}", unjoined_by(&e));
        }
        let answer = self.wire.recv().await;
        let key = self.conn.peer();
        self.conn.close();
        match answer {
            Ok(Msg::Joined { session, session_name, role, let_in_by }) => Ok(Joined {
                machine: self.machine,
                key,
                session,
                session_name: peer_text(&session_name),
                role,
                relay: self.relay,
                let_in_by,
            }),
            Ok(Msg::Refused(why)) => bail!("{}", peer_text(&why)),
            // Both said yes: the machine may have recorded this one before
            // its word was lost, so how it ended is unknown, never a failure.
            Ok(other) => {
                bail!("{}", unjoined_by(&Unpaired::Unknown(format!("it sent {} where Joined was due", other.kind()))))
            }
            Err(e) => bail!("{}", unjoined_by(&Unpaired::Unknown(format!("{e:#}")))),
        }
    }
}

/// Why a joiner whose proof was sent got no `Welcome`.
enum NotWelcomed {
    /// The machine said why, or said something else: in these words.
    Said(String),
    /// Nothing more came: the connection may say why it ended.
    Broken(anyhow::Error),
}

/// The machine's `Welcome` to a joiner whose proof it took, and its home
/// relay, which it says next.
async fn welcomed(
    wire: &mut Wire,
    shown: &str,
) -> std::result::Result<(pair::Welcome, Option<RelayAddress>), NotWelcomed> {
    let welcome = match wire.recv().await {
        Ok(Msg::Welcome(welcome)) => welcome,
        Ok(Msg::Refused(why)) => return Err(NotWelcomed::Said(peer_text(&why))),
        Ok(other) => return Err(NotWelcomed::Said(format!("{shown} sent {} where Welcome was due", other.kind()))),
        Err(e) => return Err(NotWelcomed::Broken(e)),
    };
    let relay = wire.recv_home_relay().await.map_err(NotWelcomed::Broken)?;
    Ok((welcome, relay))
}

/// A machine with no live invite takes a `yori-pair` connection for a
/// pairing: refused before anything is read with no pairing window open
/// ([`pair::NO_WINDOW`]), or by the window that is ([`pair::JOIN_AT_WINDOW`]).
/// Either way the key code lets nobody in there, which the joiner is told
/// as a wrong code is ([`WRONG_CODE`]), never as a pairing: they never
/// tried to pair. It says no more than the machine's refusal did.
fn in_invite_words(e: anyhow::Error) -> anyhow::Error {
    let why = format!("{e:#}");
    if why.contains(pair::NO_WINDOW) || why.contains(pair::JOIN_AT_WINDOW) {
        return anyhow::anyhow!(WRONG_CODE);
    }
    e
}

/// Why a join ended at the exchange, in a joiner's words.
fn unjoined(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Unpaired>() {
        Some(u) => unjoined_by(u),
        None => format!("{e:#}"),
    }
}

/// How a join's confirmation ended, in a joiner's words: nothing recorded.
pub fn unjoined_by(u: &Unpaired) -> String {
    match u {
        Unpaired::No | Unpaired::TheySaidNo => "the codes didn't match: nothing was recorded".into(),
        Unpaired::NotInTime => "the codes weren't confirmed in time: nothing was recorded".into(),
        Unpaired::Refused(why) | Unpaired::Broken(why) => format!("{}: nothing was recorded", peer_text(why)),
        Unpaired::GaveUp => "the join was given up: nothing was recorded".into(),
        Unpaired::Unknown(why) => format!(
            "the machine never said whether you joined ({}): ask whoever invited you whether you are listed in \
             their `yori trust ls`; if you are, add the machine with `yori machines add`, or ask them for a new \
             invite",
            peer_text(why)
        ),
    }
}

/// The reason the machine closed `conn` with, if it refused it.
async fn refusal(conn: &Connection) -> Option<String> {
    match tokio::time::timeout(Duration::from_secs(1), conn.closed()).await {
        Ok(Ended::Refused(why) | Ended::Busy(why)) => Some(why),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wrong_code_refusal_names_every_reason_at_once() {
        for reason in ["mistyped", "it expired", "used already", "taken away", "ask whoever invited you"] {
            assert!(WRONG_CODE.contains(reason), "{reason}");
        }
        // A peer's text is cut past this: the joiner reads it whole.
        assert!(WRONG_CODE.chars().count() <= crate::name::MAX_PEER_TEXT, "{}", WRONG_CODE.chars().count());
        assert_eq!(peer_text(WRONG_CODE), WRONG_CODE);
    }

    #[test]
    fn a_machine_taking_no_key_code_is_said_to_a_joiner_in_invite_words() {
        // The owner's sign-off run: a
        // code taken away, at a machine with no other invite live, was
        // refused as "nobody is pairing with this machine now".
        for refused in [pair::NO_WINDOW, pair::JOIN_AT_WINDOW] {
            let said = format!("{:#}", in_invite_words(anyhow::anyhow!(refused)));
            assert_eq!(said, WRONG_CODE);
            assert!(!said.contains("pair"), "{said}");
        }
        let other = format!("{:#}", in_invite_words(anyhow::anyhow!("nobody is there to let you in")));
        assert_eq!(other, "nobody is there to let you in", "other refusals stay as they are");
    }

    #[test]
    fn a_join_that_ended_unagreed_says_nothing_was_recorded() {
        for u in [Unpaired::No, Unpaired::TheySaidNo, Unpaired::NotInTime, Unpaired::Broken("hung up".into())] {
            let said = unjoined_by(&u);
            assert!(said.ends_with("nothing was recorded"), "{said}");
            assert!(!said.contains("paired"), "{said}");
        }
        // Once this side said yes and heard nothing, it can't know.
        let unknown = unjoined_by(&Unpaired::Unknown("hung up".into()));
        assert!(unknown.contains("never said whether you joined") && !unknown.contains("nothing was"), "{unknown}");
        assert!(unknown.contains("yori trust ls") && unknown.contains("new invite"), "{unknown}");
        assert!(!unknown.contains("join again"), "a used code can't join again: {unknown}");
        // What a peer sent is shown made safe.
        assert!(!unjoined_by(&Unpaired::Refused("a\u{1b}[2Jb\u{202e}".into())).contains('\u{1b}'));
    }
}
