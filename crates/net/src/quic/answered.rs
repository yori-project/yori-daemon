//! What a dialer's handshake came to, by whichever path it went: the
//! connection with the key and protocol its machine proved, or why there
//! is none.

use super::{Alpn, Ended, alpn_of, peer_key};
use crate::key::PublicKey;
use crate::tls::{Expect, Seen};

/// A handshake turned away because the machine takes no connection now,
/// in words.
pub(super) const BUSY_NOW: &str = "it is too busy to take a connection now";

/// A handshake that heard nothing back, in words.
pub(super) const NO_ANSWER: &str = "no answer";

/// A handshake that gave a connection, and what its machine proved.
pub(super) struct Answered {
    pub conn: quinn::Connection,
    pub peer: PublicKey,
    pub alpn: Alpn,
}

/// A handshake that gave none: the key that answered, if one did, and
/// why in words.
pub(super) type Unanswered = (Option<PublicKey>, String);

/// What the handshake that ended as `result` (`Err`: its time ran out)
/// gave, `expect` being who was dialed and `seen` the key TLS saw.
pub(super) fn answered(
    result: Result<Result<quinn::Connection, quinn::ConnectionError>, tokio::time::error::Elapsed>,
    expect: Expect,
    seen: &Seen,
) -> Result<Answered, Unanswered> {
    let conn = match result {
        Ok(Ok(conn)) => conn,
        Ok(Err(e)) => return Err((seen.get(), describe(&e))),
        Err(_) => return Err((seen.get(), NO_ANSWER.into())),
    };
    let peer = peer_key(&conn).ok_or_else(|| (None, "it showed no Ed25519 key".to_string()))?;
    let wrong = match expect {
        Expect::Key(k) => k != peer,
        Expect::Fingerprint(f) => f != peer.fingerprint(),
        Expect::Any => false,
    };
    if wrong {
        conn.close(quinn::VarInt::from_u32(0), b"");
        return Err((Some(peer), "another key".into()));
    }
    let alpn = alpn_of(&conn).ok_or_else(|| (None, "it agreed on no protocol".to_string()))?;
    Ok(Answered { conn, peer, alpn })
}

/// A failed handshake in words.
fn describe(e: &quinn::ConnectionError) -> String {
    match e {
        quinn::ConnectionError::TimedOut => NO_ANSWER.into(),
        quinn::ConnectionError::ConnectionClosed(close)
            if close.error_code == quinn::TransportErrorCode::crypto(0x78) =>
        {
            // TLS's no_application_protocol.
            "it doesn't speak this protocol".into()
        }
        quinn::ConnectionError::ConnectionClosed(close)
            if close.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED =>
        {
            BUSY_NOW.into()
        }
        other => Ended::of(other, false).to_string(),
    }
}
