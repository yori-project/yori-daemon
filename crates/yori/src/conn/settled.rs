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
use yori_proto::settle::dial::{self, settle_on_socket};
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
    match settle_on_socket(stream, &socket, SPOKEN_AFTER_LEGACY).await? {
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
pub(super) async fn greeted(r: Rd, w: Wr) -> Result<Conn> {
    let mut conn = Conn::new(r, w, Speech::One);
    let hello = m1::Hello { name: user_name(), capabilities: capabilities_read() };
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

/// What `yori`'s own connection reads, as its hello lists it: what the
/// client crate reads, and a daemon's answer to restarting in place,
/// which only `yori restart` asks for. Never the daemon's list.
fn capabilities_read() -> Vec<String> {
    let in_place = std::iter::once(&yori_proto::capability::IN_PLACE);
    yori_client::CAPABILITIES_READ.iter().chain(in_place).map(|c| c.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_client::fake::in_major_one;

    /// `yori`'s hello in major 1 lists what the client crate reads, then
    /// `in-place`, in that order: never the daemon's list, which has
    /// `in-place` among the rest. The daemon doesn't act on a hello's list
    /// yet: this holds what `yori` says it reads for when it does.
    #[tokio::test]
    async fn yoris_hello_lists_what_the_client_crate_reads_and_in_place() {
        let (client, daemon) = UnixStream::pair().unwrap();
        let (cr, cw) = client.into_split();
        let (dr, dw) = daemon.into_split();
        let playing = async {
            let mut rd = proto::reader(dr);
            let hello = in_major_one::hello(&mut rd).await.expect("a hello");
            in_major_one::welcome(&mut proto::writer(dw)).await.expect("welcomed");
            hello
        };
        let (greeted, hello) = tokio::join!(greeted(Box::new(cr), Box::new(cw)), playing);
        greeted.expect("greeted");
        let mut read: Vec<&str> = yori_client::CAPABILITIES_READ.to_vec();
        read.push(yori_proto::capability::IN_PLACE);
        assert_eq!(hello.capabilities, read);
    }
}
