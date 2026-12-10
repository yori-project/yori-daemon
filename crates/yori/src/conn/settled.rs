//! Settling the major with this machine's daemon on its socket: the
//! preamble offers the majors after legacy; a daemon of this flow answers
//! and is greeted in major 1, and one of 0.1.1 doesn't, and is greeted in
//! legacy on a new connection.

use super::{Conn, Rd, Speech, Wr, user_name};
use crate::home;
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use tokio::net::UnixStream;
use yori_proto::major::SPOKEN_AFTER_LEGACY;
use yori_proto::settle::dial::{self, settle};
use yori_proto::{self as proto, m1};

/// What settling the major with this machine's daemon came to.
pub enum Settled {
    /// A daemon of this flow, greeted in major 1.
    One(Box<Conn>),
    /// A daemon of 0.1.1 or older: a new connection, nothing said on it
    /// yet, for a hello in legacy.
    Legacy(UnixStream),
}

/// Settle the major with this machine's daemon on `stream`, nothing said
/// on it yet: greeted in major 1 when it answers the preamble, else a new
/// connection for legacy. Its refusal is the `Err`, in its words. A daemon
/// that never answers is given up on, as a hello is.
pub async fn settle_here(stream: UnixStream) -> Result<Settled> {
    tokio::time::timeout(super::HELLO_WAIT, settled(stream))
        .await
        .map_err(|_| anyhow::anyhow!("the daemon didn't answer within {} s", super::HELLO_WAIT.as_secs()))?
}

async fn settled(stream: UnixStream) -> Result<Settled> {
    let socket = home::socket()?;
    let mut given = Some(stream);
    let connect = move || {
        let (given, socket) = (given.take(), socket.clone());
        async move {
            let stream = match given {
                Some(stream) => stream,
                None => UnixStream::connect(&socket).await?,
            };
            Ok(stream.into_split())
        }
    };
    match settle(connect, SPOKEN_AFTER_LEGACY).await? {
        dial::Settled::Major { rd, wr, .. } => {
            Ok(Settled::One(Box::new(greeted(Box::new(rd.into_inner()), Box::new(wr.into_inner())).await?)))
        }
        dial::Settled::Legacy { rd, wr } => {
            let stream = rd.into_inner().reunite(wr.into_inner()).context("taking the new connection back")?;
            Ok(Settled::Legacy(stream))
        }
        dial::Settled::Refused(why) => bail!(why),
    }
}

/// Say hello in major 1 on `r` and `w`, the major settled.
async fn greeted(r: Rd, w: Wr) -> Result<Conn> {
    let mut conn = Conn::new(r, w, Speech::One);
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let hello = m1::Hello { name: user_name(), capabilities };
    proto::send_frame(&mut conn.wr, Bytes::from(m1::encode_hello(&hello))).await?;
    let frame = proto::recv_frame(&mut conn.rd).await?.context("the daemon closed the connection")?;
    match m1::decode_greeting(&frame)? {
        m1::Greeting::Welcome(welcome) => {
            conn.id = welcome.client_id;
            conn.capabilities = welcome.capabilities;
            Ok(conn)
        }
        m1::Greeting::Refused(why) => bail!(why),
    }
}
