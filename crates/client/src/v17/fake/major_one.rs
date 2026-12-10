//! A daemon of major 1 played by the test: an event whose change this
//! client can't read has it subscribe again at once, and its listing
//! becomes the fresh snapshot.

use super::*;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_proto::m1::{self, Request};
use yori_proto::settle::answer::{Answer, encode_answer};
use yori_proto::settle::preamble::PREAMBLE_BYTES;

/// The daemon's end, in major 1.
struct One {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
}

impl One {
    /// Major 1 chosen for the preamble the client sends, and its hello
    /// welcomed.
    async fn greet(&mut self) {
        let mut preamble = [0; PREAMBLE_BYTES];
        self.rd.get_mut().read_exact(&mut preamble).await.unwrap();
        self.wr.get_mut().write_all(&encode_answer(&Answer::Chosen(1))).await.unwrap();
        let hello = self.frame().await;
        m1::decode_hello(&hello).unwrap();
        let build = proto::Build { release: "0.1.2".into(), build: "0123456789ab".into() };
        let welcome = m1::Welcome { client_id: 1, role: proto::Role::Owner, capabilities: Vec::new(), build };
        self.send(m1::encode_greeting(&m1::Greeting::Welcome(welcome))).await;
    }

    async fn frame(&mut self) -> Vec<u8> {
        let frame = tokio::time::timeout(Duration::from_secs(10), proto::recv_frame(&mut self.rd)).await;
        frame.expect("the client sent nothing for 10 s").unwrap().expect("the client hung up").to_vec()
    }

    async fn send(&mut self, frame: Vec<u8>) {
        proto::send_frame(&mut self.wr, Bytes::from(frame)).await.unwrap();
    }

    /// The id of the client's next request, a subscription.
    async fn subscribed(&mut self) -> u64 {
        match m1::decode_request(&self.frame().await).unwrap() {
            Request::Message { channel: 0, msg: ClientMsg::Subscribe { id, .. } } => id,
            other => panic!("not a subscription: {other:?}"),
        }
    }

    /// The snapshot answering subscription `id`, at `seq`, of `sessions`.
    async fn snapshot(&mut self, id: u64, seq: u64, sessions: Vec<proto::SessionInfo>) {
        let snapshot = ServerMsg::Snapshot { id: Some(id), epoch: 1, seq, sessions, pins: None };
        self.send(m1::encode_server(0, &snapshot).unwrap()).await;
    }
}

/// Event `seq` of a change no release has: `Change`'s field 900, a varint.
fn event_of_a_change_no_release_has(seq: u8) -> Vec<u8> {
    let change = [0xa0, 0x38, 0x01];
    let event = [&[0x08, seq, 0x12, change.len() as u8][..], &change].concat();
    // The envelope's `event`, field 12.
    [&[0x62, event.len() as u8][..], &event].concat()
}

#[tokio::test]
async fn an_event_whose_change_it_cant_read_has_it_subscribe_again_and_list_the_fresh_snapshot() {
    let core = new_core();
    core.for_tests.speaks_major_one.store(true, std::sync::atomic::Ordering::Relaxed);
    let (client, daemon) = tokio::io::duplex(64 << 10);
    let (cr, cw) = tokio::io::split(client);
    let (dr, dw) = tokio::io::split(daemon);
    let mut d = One { rd: proto::reader(dr), wr: proto::writer(dw) };
    let serve = async {
        d.greet().await;
        let id = d.subscribed().await;
        d.snapshot(id, 0, Vec::new()).await;
    };
    let (established, ()) = tokio::join!(core.establish(Box::new(cr), Box::new(cw), LOCAL, None), serve);
    established.unwrap();

    d.send(event_of_a_change_no_release_has(1)).await;
    let id = d.subscribed().await;
    let api = proto::SessionInfo {
        id: 7,
        name: "api".into(),
        members: Vec::new(),
        terminals: Vec::new(),
        structure: Default::default(),
        role: None,
        shared: false,
    };
    d.snapshot(id, 1, vec![api]).await;
    let mut listing = core.subscribe();
    let listed = tokio::time::timeout(Duration::from_secs(10), listing.wait_for(|s| !s.is_empty())).await;
    let names: Vec<String> =
        listed.expect("the fresh snapshot never listed").unwrap().iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["api"], "the fresh snapshot's sessions");
}
