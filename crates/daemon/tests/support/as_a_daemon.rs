//! Speaking to one of this build's holders as a daemon would, in major 1:
//! the preamble, the hellos, then a message at a time each way.

use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::holder::m1::{self as wire, Received};
use yori_proto::holder::settling::{Settled, dial};
use yori_proto::holder::{self as hp, FromHolder, Hello, ToHolder};
use yori_proto::{recv_frame, send_frame};

/// Settle major 1 with the holder on `r` and `w`, say `hello`, and read
/// the holder's hello.
pub async fn greet<R, W>(r: R, w: W, hello: &Hello) -> (hp::Reader<R>, hp::Writer<W>, Hello)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let Settled::Major { mut rd, mut wr } = dial(r, w).await.unwrap() else { panic!("the holder refused major 1") };
    send_frame(&mut wr, wire::encode_hello_to_holder(hello).into()).await.unwrap();
    let theirs = wire::decode_hello_from_holder(&recv_frame(&mut rd).await.unwrap().expect("its hello")).unwrap();
    (rd, wr, theirs)
}

pub async fn say<W: AsyncWrite + Unpin>(wr: &mut hp::Writer<W>, msg: &ToHolder) {
    send_frame(wr, wire::encode_to_holder(msg.clone()).into()).await.unwrap();
}

/// The holder's next message; `None` once it hung up.
pub async fn hear<R: AsyncRead + Unpin>(rd: &mut hp::Reader<R>) -> Option<FromHolder> {
    let frame = recv_frame(rd).await.unwrap()?;
    match wire::decode_from_holder(&frame).unwrap() {
        Received::Message(msg) => Some(msg),
        other => panic!("{other:?}"),
    }
}
