//! A daemon played by the test, on an in-memory connection: what the
//! client sends, message by message, and what it is sent back, so the
//! client's side of an exec or an attachment can be watched exactly
//! (which messages, how many, in what order) and a machine that isn't
//! answering can be had at will.

mod agent_handover;
mod asks;
mod build_told;
mod checked_end;
mod connection;
mod exec;
mod file_ops;
mod files_not_read;
mod forwards;
mod keys;
mod major_one;
mod nearby;
mod not_there;
mod orchestration;
mod reattaching;
mod removals;
mod sharing;
mod starting;
mod usage_id;
mod versions;

use super::attachment::{self, Command, MERGED_INPUT};
use super::greeting::Opened;
use super::{Core, LOCAL, Transport};
use crate::{Error, Exec, MachineState, Size};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use yori_proto::major::Major;
use yori_proto::{self as proto, ClientMsg, ExecEnd, Greeting, ServerMsg, Stream, Welcome};

/// The daemon's end of the connection.
struct Daemon {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// Set while the client's last write found the connection full: its
    /// writer waits on this daemon to read.
    client_stalled: Arc<std::sync::atomic::AtomicBool>,
    /// Its client is an Owner's, which asks its `Status` once on each
    /// connection: answered as 0.1.1 does and passed over
    /// ([`crate::fake::as_0_1_1`]).
    answers_status: bool,
}

/// The client's end for writing, saying when a write finds the connection
/// full ([`Daemon::client_stalled`]).
struct Stalls<W> {
    inner: W,
    stalled: Arc<std::sync::atomic::AtomicBool>,
}

impl<W: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Stalls<W> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let polled = std::pin::Pin::new(&mut self.inner).poll_write(cx, buf);
        self.stalled.store(polled.is_pending(), std::sync::atomic::Ordering::SeqCst);
        polled
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl Daemon {
    /// The client's next message, and its channel; a `Status` it answers
    /// ([`Daemon::answers_status`]) is passed over.
    async fn next(&mut self) -> (u16, ClientMsg) {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(10), proto::recv_frame(&mut self.rd))
                .await
                .expect("the client sent nothing for 10 s")
                .unwrap()
                .expect("the client hung up");
            match proto::decode_on::<ClientMsg>(&frame).unwrap() {
                (0, ClientMsg::Status { id }) if self.answers_status => {
                    self.send(0, &crate::fake::as_0_1_1::status(id)).await;
                }
                msg => return msg,
            }
        }
    }

    /// The client's next message within `wait`, if it sends one.
    async fn next_within(&mut self, wait: Duration) -> Option<(u16, ClientMsg)> {
        tokio::time::timeout(wait, self.next()).await.ok()
    }

    async fn send(&mut self, channel: u16, msg: &impl serde::Serialize) {
        let frame = proto::encode_on(channel, msg).unwrap();
        proto::send_frame(&mut self.wr, Bytes::from(frame)).await.unwrap();
    }
}

/// A client connected to a daemon the test plays: hello, welcome, and an
/// empty snapshot.
async fn connected() -> (Arc<Core>, Daemon) {
    connected_saying(Vec::new()).await
}

/// As [`connected`], the daemon's welcome saying it can do `capabilities`.
async fn connected_saying(capabilities: Vec<String>) -> (Arc<Core>, Daemon) {
    let core = new_core();
    let (established, d) = dial(&core, Some(capabilities)).await;
    established.unwrap();
    (core, d)
}

/// A client's core, connected to nothing yet.
fn new_core() -> Arc<Core> {
    Core::for_tests("/nonexistent/yori-fake".into())
}

/// One dial of `core` to a daemon the test plays, which welcomes it saying
/// it can do `capabilities`, or (`None`) refuses it as a daemon of version
/// 15 refuses another. How the dial went, and the daemon's end.
async fn dial(core: &Arc<Core>, capabilities: Option<Vec<String>>) -> (Result<(), Error>, Daemon) {
    dial_saying(core, capabilities).await.0
}

/// As [`dial`], with the version the client said hello in.
async fn dial_saying(core: &Arc<Core>, capabilities: Option<Vec<String>>) -> ((Result<(), Error>, Daemon), u32) {
    dial_as(core, capabilities, LOCAL).await
}

/// As [`dial_saying`], from a client that comes in as `transport` gives
/// it: an Owner's asks the daemon's status once, which is answered as
/// 0.1.1 does ([`Daemon::answers_status`]).
async fn dial_as(
    core: &Arc<Core>,
    capabilities: Option<Vec<String>>,
    transport: Transport,
) -> ((Result<(), Error>, Daemon), u32) {
    // Small, so a daemon that stops reading soon holds the client up.
    let (client, daemon) = tokio::io::duplex(4 << 10);
    let (cr, cw) = tokio::io::split(client);
    let (dr, dw) = tokio::io::split(daemon);
    let stalled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cw = Stalls { inner: cw, stalled: stalled.clone() };
    let answers_status = transport.owns_machine;
    let mut d = Daemon { rd: proto::reader(dr), wr: proto::writer(dw), client_stalled: stalled, answers_status };
    let serve = async {
        let hello = proto::recv_hello(&mut d.rd).await.unwrap().unwrap();
        let Some(capabilities) = capabilities else {
            let why = format!("protocol {} is not supported (this daemon speaks 15)", hello.version);
            proto::send_greeting(&mut d.wr, &Greeting::Refused(why)).await.unwrap();
            return hello.version;
        };
        let welcome = Welcome { client_id: 1, role: proto::Role::Owner, capabilities };
        proto::send_greeting(&mut d.wr, &Greeting::Welcome(welcome)).await.unwrap();
        let (0, ClientMsg::Subscribe { id, .. }) = d.next().await else { panic!("no subscription") };
        let snapshot = ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None };
        d.send(0, &snapshot).await;
        hello.version
    };
    let opened = Opened { halves: (Box::new(cr), Box::new(cw)), major: Major::Legacy };
    let (established, said) = tokio::join!(core.establish(opened, transport, None), serve);
    ((established, d), said)
}

/// The channel the daemon attaches terminals on.
const TERMINAL: u16 = 5;

/// Attach a terminal: the app's side of it.
async fn attached(core: &Arc<Core>, d: &mut Daemon) -> attachment::Opened {
    let opening = attachment::open(core.clone(), "#0000000000000001".into(), Size::new(80, 24), false);
    let answer = async {
        let (0, ClientMsg::Attach { id, .. }) = d.next().await else { panic!("no attach") };
        let attached = ServerMsg::Attached {
            id,
            terminal: "api/1".into(),
            cols: 80,
            rows: 24,
            screen: Bytes::from_static(b"$ "),
            terminal_id: None,
        };
        d.send(TERMINAL, &attached).await;
    };
    let (opened, ()) = tokio::join!(opening, answer);
    opened.unwrap()
}

/// Every call queued has been taken by the attachment's task.
async fn all_taken(opened: &attachment::Opened) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while opened.commands.capacity() < opened.commands.max_capacity() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the attachment's task took nothing");
}

/// The terminal's messages that aren't credit, until `until` says so.
async fn terminal_messages(d: &mut Daemon, mut until: impl FnMut(&[ClientMsg]) -> bool) -> Vec<ClientMsg> {
    let mut got = Vec::new();
    while !until(&got) {
        match d.next().await {
            (TERMINAL, ClientMsg::Credit { .. }) => {}
            (TERMINAL, msg) => got.push(msg),
            _ => {}
        }
    }
    got
}

fn keys_in(msgs: &[ClientMsg]) -> Vec<u8> {
    msgs.iter()
        .filter_map(|m| if let ClientMsg::Input(b) = m { Some(&b[..]) } else { None })
        .flatten()
        .copied()
        .collect()
}

fn online() -> MachineState {
    MachineState::Online {
        rtt: Duration::from_millis(300),
        path: crate::Path::Direct { at: "192.0.2.7:4710".parse().unwrap(), lan: false },
    }
}

/// The events the attachment gives until one `until` says so, that one
/// included.
async fn events_until(opened: &mut attachment::Opened, until: impl Fn(&crate::Event) -> bool) -> Vec<crate::Event> {
    let mut got = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = opened.events.recv().await {
            let done = until(&event);
            got.push(event);
            if done {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("not seen within 10 s: {got:?}"));
    got
}

/// Session 7, `api`, an Owner's, with `terminals`.
fn session_with(terminals: Vec<proto::TerminalInfo>) -> proto::SessionInfo {
    proto::SessionInfo {
        id: 7,
        name: "api".into(),
        members: Vec::new(),
        terminals,
        structure: Default::default(),
        role: Some(proto::Role::Owner),
        shared: false,
    }
}

/// Terminal `id`, numbered `number`, running.
fn running_terminal(id: u64, number: u32) -> proto::TerminalInfo {
    proto::TerminalInfo {
        id,
        number,
        name: None,
        command: "/bin/sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: proto::TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
        ports: Vec::new(),
        mic_ready: false,
    }
}
