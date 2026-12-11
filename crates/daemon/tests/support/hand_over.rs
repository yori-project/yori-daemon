//! Asking an in-process daemon to hand over as `yori restart` asks one of
//! this flow: in major 1, on a connection of its own, saying everything
//! the successor speaks and reads. Legacy's hand-over is refused, so a
//! test's legacy client never asks it.

use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt as _, DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Daemon, Grant, version};
use yori_proto::m1::{self, Told};
use yori_proto::major::SPOKEN_AFTER_LEGACY;
use yori_proto::settle::answer::{Answer, Heard, read_answer};
use yori_proto::settle::preamble::encode_preamble;
use yori_proto::{self as proto, BuildInfo, ClientMsg, ServerMsg, Successor};

const WAIT: Duration = Duration::from_secs(30);

/// The most in flight from the daemon while the asker isn't reading.
const BUFFER: usize = 1 << 20;

/// This build as the successor `build`, reading every file it reads but
/// the chat folder's, which no in-process daemon's test writes.
pub fn successor(build: &str) -> Successor {
    yori_daemon::this_build_as_successor(version::release_of(version::current()), build, &[])
}

/// `info`, legacy's build info, as a successor of this build.
pub fn successor_of(info: &BuildInfo) -> Successor {
    yori_daemon::this_build_as_successor(version::release_of(&info.version), &info.build, &[])
}

/// Ask `daemon`, as its owner on this machine, to hand over to `successor`
/// (with `check`, only whether it would): its answer, once the asking
/// connection has closed, so a hand-over is done with.
pub async fn hand_over(daemon: &Arc<Daemon>, successor: Successor, check: bool) -> ServerMsg {
    Asker::on(daemon, Grant::Machine).await.hand_over(successor, check).await
}

/// A connection in major 1 to an in-process daemon, said hello on.
pub struct Asker {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
}

impl Asker {
    /// Let in with `grant`, on this machine's socket.
    pub async fn on(daemon: &Arc<Daemon>, grant: Grant) -> Asker {
        let (ours, theirs) = tokio::io::duplex(BUFFER);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve(r, w, grant)));
        Asker::greeted(ours).await
    }

    /// Let in as a transport that proved a key is: over the network.
    pub async fn admitted(daemon: &Arc<Daemon>, admission: Admission) -> Asker {
        let (ours, theirs) = tokio::io::duplex(BUFFER);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve_admitted(r, w, admission)));
        Asker::greeted(ours).await
    }

    /// Settled in major 1 on `ours`, nothing said on it yet, and said
    /// hello on.
    async fn greeted(ours: DuplexStream) -> Asker {
        let (mut r, mut w) = tokio::io::split(ours);
        w.write_all(&encode_preamble(SPOKEN_AFTER_LEGACY)).await.unwrap();
        let heard = timeout(WAIT, read_answer(&mut r)).await.unwrap().unwrap();
        assert_eq!(heard, Heard::Answer(Answer::Chosen(1)));
        let mut asker = Asker { rd: proto::reader(r), wr: proto::writer(w) };
        let hello = m1::Hello { name: "asker".into(), capabilities: vec![] };
        proto::send_frame(&mut asker.wr, Bytes::from(m1::encode_hello(&hello))).await.unwrap();
        let frame = asker.frame().await.expect("a greeting");
        assert!(matches!(m1::decode_greeting(&frame).unwrap(), m1::Greeting::Welcome(_)), "not welcomed");
        asker
    }

    /// `Handover` to `successor`, as request 1: its answer.
    pub async fn hand_over(&mut self, successor: Successor, check: bool) -> ServerMsg {
        self.ask(ClientMsg::Handover { id: 1, successor, force: false, check }).await
    }

    /// Send `msg` on channel 0: its answer, or its refusal as an `Error`,
    /// what came before it passed over.
    pub async fn ask(&mut self, msg: ClientMsg) -> ServerMsg {
        let id = msg.id().expect("a request");
        // Major 1 says no id as 0: an error answering request 0 would come
        // back with none, and never be matched.
        assert_ne!(id, 0, "a request of major 1 is numbered from 1");
        let frame = m1::encode_client(0, &msg).expect("major 1 carries it");
        proto::send_frame(&mut self.wr, Bytes::from(frame)).await.unwrap();
        loop {
            let frame = self.frame().await.expect("the daemon hung up");
            match m1::decode_told(&frame).unwrap() {
                Told::Message { channel: 0, msg } if msg.id() == Some(id) => return msg,
                Told::Refused(refused) if refused.id == id => {
                    return ServerMsg::Error { id: Some(id), message: refused.why };
                }
                _ => {}
            }
        }
    }

    /// The next thing it is told, on any channel.
    pub async fn told(&mut self) -> Told {
        let frame = self.frame().await.expect("the daemon hung up");
        m1::decode_told(&frame).unwrap()
    }

    async fn frame(&mut self) -> Option<Bytes> {
        timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("the daemon didn't answer").unwrap()
    }
}
