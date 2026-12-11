//! Tests only (the `test-hooks` feature): a daemon a test plays, on an
//! in-memory connection, for a [`Client`] that is otherwise the real one.
//! The test reads what the client sends, message by message, and sends
//! what it likes back, as a daemon of the version it plays says it, so a
//! client's view of a scripted daemon (of this version, or an
//! older one) can be checked without a daemon: the app's panes and `yori
//! attach` both hear the same stream.
//!
//! The protocol's types are the test's to build here, so this module hands
//! them out ([`proto`]); nothing else of the crate does.

use crate::{Attachment, Client, Error, Runtime, Size, TerminalId};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
pub use yori_proto as proto;
use yori_proto::{ClientMsg, Greeting, ServerMsg, Welcome};

pub mod as_0_1_1;
pub mod control_script;
pub mod in_major_one;

/// The channel the daemon a test plays attaches a terminal on.
pub const CHANNEL: u16 = 5;

/// How long the daemon waits for the client's next message.
const WAIT: Duration = Duration::from_secs(10);

/// The daemon's end of the connection.
pub struct FakeDaemon {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// The version it speaks, as its client reads it.
    speaks: u32,
}

impl FakeDaemon {
    /// The version this daemon speaks, as its client reads what it sends.
    pub fn speaks(&self) -> u32 {
        self.speaks
    }

    /// The client's next message and its channel. Panics if none comes
    /// within 10 s, or the client hung up. The `Status` an Owner's client
    /// asks once on each connection, for the build 0.1.1's welcome doesn't
    /// say, is answered as 0.1.1 does ([`as_0_1_1`]) and passed over.
    pub async fn next(&mut self) -> (u16, ClientMsg) {
        self.next_within(WAIT).await.expect("the client sent nothing for 10 s")
    }

    /// The client's next message and its channel, if one comes within
    /// `wait`: `None` once that long passed with nothing. A `Status` is
    /// answered and passed over, as by [`FakeDaemon::next`].
    pub async fn next_within(&mut self, wait: Duration) -> Option<(u16, ClientMsg)> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let frame = tokio::time::timeout_at(deadline, proto::recv_frame(&mut self.rd)).await.ok()?;
            let frame = frame.expect("reading the client").expect("the client hung up");
            match proto::decode_on(&frame).expect("a message the daemon can read") {
                (0, ClientMsg::Status { id }) => self.send_as_said(0, &as_0_1_1::status(id)).await,
                msg => return Some(msg),
            }
        }
    }

    /// The client's next message on `channel` that isn't credit, passing
    /// over everything else.
    pub async fn next_on(&mut self, channel: u16) -> ClientMsg {
        loop {
            match self.next().await {
                (_, ClientMsg::Credit { .. }) => {}
                (c, msg) if c == channel => return msg,
                _ => {}
            }
        }
    }

    /// Send `msg` on `channel`.
    pub async fn send(&mut self, channel: u16, msg: &ServerMsg) {
        self.send_as_said(channel, msg).await;
    }

    async fn send_as_said(&mut self, channel: u16, msg: &impl serde::Serialize) {
        let frame = proto::encode_on(channel, msg).expect("a message this version can send");
        proto::send_frame(&mut self.wr, Bytes::from(frame)).await.expect("the client hung up");
    }
}

/// The version each capability came with, for those after 17: what a
/// daemon of an older version doesn't say (`proto::daemon_version` reads
/// a daemon's version from them).
const SINCE: &[(&str, u32)] = &[
    ("asks", 18),
    ("roles", 19),
    ("control-news", 20),
    ("access-news", 20),
    ("agent-status", 21),
    ("session-history", proto::HISTORY_SINCE),
    ("agent-list", proto::AGENT_LIST_SINCE),
    ("seen", proto::SEEN_SINCE),
    ("orchestrate", proto::ORCHESTRATE_SINCE),
    ("shared", proto::SHARED_SINCE),
    ("private-move", proto::PRIVATE_MOVE_SINCE),
    ("machine-seen", proto::MACHINE_SEEN_SINCE),
    ("reach-kind", proto::REACH_KIND_SINCE),
    ("nearby-pushed", proto::NEARBY_PUSHED_SINCE),
    ("restarting", proto::RESTARTING_SINCE),
    ("release", proto::RELEASE_SINCE),
    ("worktrees", proto::WORKTREES_SINCE),
    ("worktree-sizes", proto::WORKTREE_SIZES_SINCE),
    ("conversation", proto::CONVERSATION_SINCE),
    ("relay", proto::RELAY_SINCE),
    ("chat", proto::CHAT_SINCE),
];

/// What a daemon of `version` (17 to this build's) says it can do: this
/// build's capabilities less those that came after it. Panics for a
/// capability of this build's this module doesn't know the version of,
/// which a new one must be given above.
pub fn capabilities(version: u32) -> Vec<String> {
    proto::CAPABILITIES
        .iter()
        .filter(|c| match SINCE.iter().find(|(name, _)| name == *c) {
            Some((_, since)) => *since <= version,
            None => true,
        })
        .map(|c| c.to_string())
        .collect()
}

/// A [`Client`] of a daemon of `version` the test plays: it welcomes the
/// client as connection `me`, saying the capabilities of its version
/// ([`capabilities`]), and answers its subscription with an empty
/// snapshot. The client never reaches another daemon by itself.
pub async fn client(version: u32, me: u64) -> Result<(Client, FakeDaemon), Error> {
    client_listing(version, me, Vec::new()).await
}

/// As [`client`], a client of the home `home`: its chat folder there, and
/// the machine it reaches that home's own (as on its socket).
pub async fn client_of_home(home: std::path::PathBuf, version: u32, me: u64) -> Result<(Client, FakeDaemon), Error> {
    let runtime = Arc::new(Runtime::new()?);
    let core = crate::v17::Core::for_tests(home);
    let d = connect(&runtime, &core, version, me, Vec::new()).await?;
    Ok((Client { core, runtime }, d))
}

/// As [`client`], its snapshot listing `sessions`.
pub async fn client_listing(
    version: u32,
    me: u64,
    sessions: Vec<proto::SessionInfo>,
) -> Result<(Client, FakeDaemon), Error> {
    let runtime = Arc::new(Runtime::new()?);
    let core = crate::v17::Core::for_tests("/nonexistent/yori-fake".into());
    let d = connect(&runtime, &core, version, me, sessions).await?;
    Ok((Client { core, runtime }, d))
}

/// The client's connection ends, and it reaches the daemon again: a new
/// connection, which a daemon of `version` the test plays welcomes as `me`
/// and answers with a snapshot listing `sessions`. Its attachments say
/// `Reconnecting`, and attach again on it ([`FakeDaemon::next`] reads
/// their `Attach`).
pub async fn reconnect(
    client: &Client,
    version: u32,
    me: u64,
    sessions: Vec<proto::SessionInfo>,
) -> Result<FakeDaemon, Error> {
    client.core.end_for_tests();
    connect(&client.runtime, &client.core, version, me, sessions).await
}

/// Say hello on a new in-memory connection of `core` and serve it as a
/// daemon of `version`.
async fn connect(
    runtime: &Arc<Runtime>,
    core: &Arc<crate::v17::Core>,
    version: u32,
    me: u64,
    sessions: Vec<proto::SessionInfo>,
) -> Result<FakeDaemon, Error> {
    let (ours, theirs) = tokio::io::duplex(64 << 10);
    let (cr, cw) = tokio::io::split(ours);
    let (dr, dw) = tokio::io::split(theirs);
    let mut d = FakeDaemon { rd: proto::reader(dr), wr: proto::writer(dw), speaks: version };
    let establishing = {
        let core = core.clone();
        runtime.run(async move { core.establish_for_tests(Box::new(cr), Box::new(cw)).await })
    };
    let serve = async {
        let hello = proto::recv_hello(&mut d.rd).await.expect("a hello").expect("a hello");
        let capabilities = capabilities(version);
        d.speaks = proto::daemon_version(hello.version, &capabilities);
        let welcome = Welcome { client_id: me, role: proto::Role::Owner, capabilities };
        proto::send_greeting(&mut d.wr, &Greeting::Welcome(welcome)).await.expect("the client hung up");
        let (0, ClientMsg::Subscribe { id, .. }) = d.next().await else { panic!("the client didn't subscribe") };
        d.send(0, &ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions, pins: None }).await;
    };
    let (established, ()) = tokio::join!(establishing, serve);
    established??;
    Ok(d)
}

/// Attach `terminal` on `client`, the daemon answering on [`CHANNEL`] that
/// it is attached as `address`, at `size`, showing `screen`; from 22, with
/// the terminal's id when `terminal` is one.
pub async fn attach(
    client: &Client,
    daemon: &mut FakeDaemon,
    terminal: &str,
    address: &str,
    size: Size,
    screen: &'static [u8],
) -> Result<Attachment, Error> {
    attach_named(client, daemon, terminal, address, proto::parse_id(terminal), size, screen).await
}

/// As [`attach`], the daemon naming the terminal's id `id` (sent only in
/// 22 or later, the version that added it).
pub async fn attach_named(
    client: &Client,
    daemon: &mut FakeDaemon,
    terminal: &str,
    address: &str,
    id: Option<u64>,
    size: Size,
    screen: &'static [u8],
) -> Result<Attachment, Error> {
    let terminal_id = id;
    let answer = async {
        let id = loop {
            if let (0, ClientMsg::Attach { id, .. }) = daemon.next().await {
                break id;
            }
        };
        let attached = ServerMsg::Attached {
            id,
            terminal: address.into(),
            cols: size.cols,
            rows: size.rows,
            screen: Bytes::from_static(screen),
            terminal_id,
        };
        daemon.send(CHANNEL, &attached).await;
    };
    let terminal = TerminalId::new(terminal);
    let (attached, ()) = tokio::join!(client.attach(&terminal, size), answer);
    attached
}
