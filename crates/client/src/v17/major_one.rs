//! Greeting a daemon in major 1: the preamble offering it, then major 1's
//! hello and welcome. Clients offer legacy until major 1 carries every
//! message they send, so only tests take this way for now
//! ([`crate::Client::connect_in_major_one_for_tests`]).

use super::speech::Speech;
use super::{Rd, Wr};
use crate::Error;
use bytes::Bytes;
use tokio::io::AsyncWriteExt as _;
use yori_proto::major::{Major, SPOKEN_AFTER_LEGACY};
use yori_proto::settle::answer::{Answer, Heard, read_answer};
use yori_proto::settle::preamble::encode_preamble;
use yori_proto::{self as proto, Welcome, m1};

/// Offer major 1 on `rd` and `wr`, nothing said on them yet, and say
/// hello as `name`: the daemon's welcome, as legacy's for the rest of the
/// client. A daemon that doesn't choose major 1, or refuses, is no daemon
/// for this client.
pub(super) async fn greeted(
    rd: &mut proto::Reader<Rd>,
    wr: &mut proto::Writer<Wr>,
    name: &str,
) -> Result<(Welcome, Speech), Error> {
    wr.get_mut().write_all(&encode_preamble(SPOKEN_AFTER_LEGACY)).await.map_err(|_| Error::Disconnected)?;
    match read_answer(rd.get_mut()).await {
        Ok(Heard::Answer(Answer::Chosen(n))) if n == Major::One.number() => {}
        Ok(Heard::Answer(Answer::Refused(why))) => {
            return Err(Error::NoDaemon(format!("it refused this client: {}", crate::peer_text(&why))));
        }
        _ => return Err(Error::NoDaemon("it didn't choose major 1".into())),
    }
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let hello = m1::Hello { name: name.to_string(), capabilities };
    proto::send_frame(wr, Bytes::from(m1::encode_hello(&hello))).await.map_err(|_| Error::Disconnected)?;
    let frame = proto::recv_frame(rd).await.ok().flatten().ok_or(Error::Disconnected)?;
    match m1::decode_greeting(&frame) {
        Ok(m1::Greeting::Welcome(m1::Welcome { client_id, role, capabilities, .. })) => {
            Ok((Welcome { client_id, role, capabilities }, Speech::One))
        }
        Ok(m1::Greeting::Refused(why)) => {
            Err(Error::NoDaemon(format!("it refused this client: {}", crate::peer_text(&why))))
        }
        Err(e) => Err(Error::NoDaemon(format!("its greeting didn't read: {e:#}"))),
    }
}
