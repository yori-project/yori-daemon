//! A member the daemon stops trusting: from the moment it does, nothing
//! the member sends is acted on, and the connection's chat watches still
//! say why they ended before it closes, however long one takes to (a
//! member that doesn't read holds its watch's `ChatEnded` up). A chat
//! watch here is one that can say so only once the test lets it.

use crate::worktrees::scratch::Scratch;
use crate::{Channel, Config, Credit, Daemon, Lane, Launch, TaskGuard, version};
use bytes::Bytes;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::Notify;
use tokio::time::timeout;
use yori_net::DeviceKey;
use yori_proto::{self as proto, ChatEnd, ClientMsg, Greeting, Hello, Role, ServerMsg};

const WAIT: Duration = Duration::from_secs(10);
/// The channel of the member's chat watch (any number it has free).
const WATCH: u16 = 200;
const SECRET: &str = "typed after the trust went";
/// The id of a request sent after the trust went.
const ASKED_AFTER: u64 = 77;

#[tokio::test(flavor = "multi_thread")]
async fn nothing_an_untrusted_member_sends_is_acted_on_and_its_chat_watch_says_why_first() {
    let home = Scratch::new();
    let mut config =
        Config::new(Some(home.path().to_path_buf()), None, version::info("hangup"), Launch::InProcess, Vec::new());
    config.any_port = true;
    let d = Daemon::start(config).await.unwrap();
    let mut alice = Link::connect(&d, None).await;
    start_session(&home, &mut alice).await;
    let key = DeviceKey::generate().unwrap();
    d.trust_member(&key.public(), "ben", d.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let mut ben = Link::connect(&d, Some(d.admit(&key.public()).unwrap())).await;
    // The first to attach drives: ben, and he types.
    let ben_on = ben.attach().await;
    let alice_on = alice.attach().await;
    ben.send(ben_on, ClientMsg::Input(Bytes::from_static(b"first\n"))).await;
    alice.output_until(alice_on, "first").await;
    let may_end = slow_chat_watch(&d);

    let untrust = ClientMsg::Untrust { id: 99, who: "ben".into(), session: Some("api".into()), check: false };
    alice.send(0, untrust).await;
    // His roles go only once nothing he sends is read any more.
    wait_until(|| bens(&d).is_none_or(|conn| conn.grant.roles().is_some_and(|roles| roles.is_empty()))).await;
    ben.send_if_open(ben_on, ClientMsg::Input(Bytes::from(format!("{SECRET}\n")))).await;
    ben.send_if_open(0, ClientMsg::Status { id: ASKED_AFTER }).await;
    // Were they read, the keys would be echoed and the request answered
    // (if only refused) by now.
    tokio::time::sleep(Duration::from_millis(300)).await;
    may_end.notify_one();

    let told = ben.until_hung_up().await;
    let ended = told.iter().position(|(on, msg)| *on == WATCH && *msg == ServerMsg::ChatEnded(ChatEnd::NoRole));
    let reason = told.iter().position(|(on, msg)| {
        *on == 0 && matches!(msg, ServerMsg::LetInNoMore { why } if why.contains("no longer trusts"))
    });
    assert!(matches!((ended, reason), (Some(e), Some(r)) if e < r), "its watch said why before the reason: {told:?}");
    assert!(!told.iter().any(|(_, msg)| msg.id() == Some(ASKED_AFTER)), "his request was acted on: {told:?}");
    let echoed = alice.output_within(alice_on, Duration::from_millis(500)).await;
    assert!(!echoed.contains(SECRET), "his input was acted on: {echoed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn while_its_chat_watches_say_why_an_untrusted_member_drives_nothing_and_is_sent_nothing() {
    let home = Scratch::new();
    let d = in_process(&home).await;
    let mut alice = Link::connect(&d, None).await;
    start_session(&home, &mut alice).await;
    let api = d.session_id("api").unwrap();
    let (ben_key, cy_key) = (DeviceKey::generate().unwrap(), DeviceKey::generate().unwrap());
    d.trust_member(&ben_key.public(), "ben", api, Role::Editor).await.unwrap();
    d.trust_member(&cy_key.public(), "cy", api, Role::Editor).await.unwrap();
    let mut ben = Link::connect(&d, Some(d.admit(&ben_key.public()).unwrap())).await;
    let mut cy = Link::connect(&d, Some(d.admit(&cy_key.public()).unwrap())).await;
    // Ben attaches first, so he drives.
    let ben_on = ben.attach().await;
    let cy_on = cy.attach().await;
    let alice_on = alice.attach().await;
    let terminal = d.sessions.lock().unwrap().resolve("api/1", |_| true).unwrap();
    let (ben_id, cy_id) = (named(&d, "ben").unwrap().id, named(&d, "cy").unwrap().id);
    assert!(terminal.is_driven_by(ben_id));
    // He begins putting a file there.
    let put = ClientMsg::Put { id: 30, terminal: "api/1".into(), name: "half.txt".into(), size: 4 };
    ben.send(0, put).await;
    let (putting, ready) = ben.answer_on(30).await;
    assert!(matches!(ready, ServerMsg::Ready { .. }), "{ready:?}");
    ben.send(putting, ClientMsg::Data(Bytes::from_static(b"ab"))).await;
    let may_end = slow_chat_watch(&d);

    let untrust = ClientMsg::Untrust { id: 99, who: "ben".into(), session: Some("api".into()), check: false };
    alice.send(0, untrust).await;
    // While his chat watch has yet to say why: he drives nothing at once,
    // so another member takes control at once, and what follows reaches
    // nobody of his.
    // (Within half the chat watches' wait: he drove all of it before.)
    let at_once = crate::flush_wait() / 2;
    wait_within(at_once, || !terminal.is_driven_by(ben_id)).await;
    // His other channels are closed (a closed one's number held, its
    // task gone), his put among them.
    let only_watches = || {
        named(&d, "ben").is_none_or(|conn| {
            conn.channels.lock().unwrap().values().all(|c| matches!(c.lane, Lane::Chat | Lane::Closing))
        })
    };
    wait_within(at_once, only_watches).await;
    cy.send(cy_on, ClientMsg::TakeControl { id: 5 }).await;
    wait_within(at_once, || terminal.is_driven_by(cy_id)).await;
    cy.send(cy_on, ClientMsg::Input(Bytes::from_static(b"while he goes\n"))).await;
    alice.output_until(alice_on, "while he goes").await;
    may_end.notify_one();

    let told = ben.until_hung_up().await;
    let sent_him = told.iter().any(|(on, msg)| {
        *on == ben_on
            && matches!(msg, ServerMsg::Output(bytes) if String::from_utf8_lossy(bytes).contains("while he goes"))
    });
    assert!(!sent_him, "output went to him as he went: {told:?}");
    assert!(told.iter().any(|(on, msg)| *on == WATCH && *msg == ServerMsg::ChatEnded(ChatEnd::NoRole)), "{told:?}");
    let session = d.session_id("api").unwrap();
    // SAFETY: geteuid has no memory effects.
    let folder = home.path().join(format!("tmp/yori-{}/put/{session:016x}", unsafe { libc::geteuid() }));
    let left: Vec<_> =
        std::fs::read_dir(&folder).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "nothing of his put is left: {left:?}");
}

/// Its worst case: a member that reads nothing, whose queue is full, and
/// whose chat watch never says why. Every wait of its teardown runs out
/// (the chat watches, the reason, its writer), and it has ended before
/// the untrust is answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_reads_nothing_has_ended_before_its_untrust_is_answered() {
    let home = Scratch::new();
    let d = in_process(&home).await;
    let mut alice = Link::connect(&d, None).await;
    start_session(&home, &mut alice).await;
    let key = DeviceKey::generate().unwrap();
    d.trust_member(&key.public(), "ben", d.session_id("api").unwrap(), Role::Editor).await.unwrap();
    let _ben = Link::connect_buffered(&d, Some(d.admit(&key.public()).unwrap()), 64).await;
    let ben = named(&d, "ben").unwrap();
    let ended = d.trusted.lock().unwrap().get(&ben.id).unwrap().ended.clone();
    let _never = slow_chat_watch(&d);
    let filler = || (0, ServerMsg::Error { id: None, message: "something he never reads".into() });
    // Full once its writer is stuck writing to him: filled, then filled
    // again after it had time to take what it could.
    while ben.out.try_send(filler()).is_ok() {}
    tokio::time::sleep(Duration::from_millis(100)).await;
    while ben.out.try_send(filler()).is_ok() {}

    let untrust = ClientMsg::Untrust { id: 99, who: "ben".into(), session: Some("api".into()), check: false };
    alice.send(0, untrust).await;
    assert!(matches!(alice.answer(99).await, ServerMsg::Untrusted { .. }));
    assert!(*ended.borrow(), "the untrust was answered while his connection was still ending");
}

/// An owner's device the daemon stops trusting: it has a role in every
/// session, so none of its chat watches ends by itself; each is stopped,
/// one busy sending among them, before it is told it is let in no more,
/// so nothing of theirs comes after that.
#[tokio::test(flavor = "multi_thread")]
async fn an_owners_device_cut_off_has_its_chat_watches_stopped_before_its_last_message() {
    let home = Scratch::new();
    let d = in_process(&home).await;
    let mut alice = Link::connect(&d, None).await;
    let key = DeviceKey::generate().unwrap();
    alice.send(0, ClientMsg::TrustAdd { id: 98, key: *key.public().as_bytes(), name: "desk".into() }).await;
    assert!(matches!(alice.answer(98).await, ServerMsg::Trusted { .. }));
    let mut desk = Link::connect(&d, Some(d.admit(&key.public()).unwrap())).await;
    let busy = busy_chat_watch(&named(&d, "desk").unwrap());
    // Busy sending as it is cut off: a task can't be stopped mid-poll.
    busy.notify_one();
    let untrust = ClientMsg::Untrust { id: 99, who: "desk".into(), session: None, check: false };
    alice.send(0, untrust).await;
    let told = desk.until_hung_up().await;
    let reason = told.iter().position(|(on, msg)| *on == 0 && matches!(msg, ServerMsg::LetInNoMore { .. }));
    let Some(reason) = reason else { panic!("never told it is let in no more: {told:?}") };
    assert!(told[reason + 1..].iter().all(|(on, _)| *on != WATCH), "its watch sent after its last message: {told:?}");
}

/// A chat watch on `conn` that, once the returned notice is given, is
/// busy (never yielding, so it can't be stopped meanwhile) for a while,
/// sends, then waits forever.
fn busy_chat_watch(conn: &crate::Conn) -> Arc<Notify> {
    let go = Arc::new(Notify::new());
    let (out, waiting) = (conn.out.clone(), go.clone());
    let task = TaskGuard::spawn(async move {
        waiting.notified().await;
        std::thread::sleep(Duration::from_millis(300));
        let _ = out.try_send((WATCH, ServerMsg::ChatAgain(proto::Again::Kept)));
        std::future::pending::<()>().await;
    });
    let watch = Channel { lane: Lane::Chat, credit: Credit::new(), _task: Some(task) };
    conn.channels.lock().unwrap().insert(WATCH, watch);
    go
}

async fn in_process(home: &Scratch) -> Arc<Daemon> {
    let mut config =
        Config::new(Some(home.path().to_path_buf()), None, version::info("hangup"), Launch::InProcess, Vec::new());
    config.any_port = true;
    Daemon::start(config).await.unwrap()
}

fn bens(d: &Arc<Daemon>) -> Option<crate::Conn> {
    named(d, "ben")
}

fn named(d: &Arc<Daemon>, name: &str) -> Option<crate::Conn> {
    d.conns.lock().unwrap().values().find(|conn| conn.name == name).cloned()
}

/// A chat watch on ben's connection that can say it ended only once the
/// returned notice is given.
fn slow_chat_watch(d: &Arc<Daemon>) -> Arc<Notify> {
    let conn = bens(d).unwrap();
    let may_end = Arc::new(Notify::new());
    let (out, waiting) = (conn.out.clone(), may_end.clone());
    let task = TaskGuard::spawn(async move {
        waiting.notified().await;
        let _ = out.send((WATCH, ServerMsg::ChatEnded(ChatEnd::NoRole))).await;
    });
    let watch = Channel { lane: Lane::Chat, credit: Credit::new(), _task: Some(task) };
    conn.channels.lock().unwrap().insert(WATCH, watch);
    may_end
}

async fn wait_until(holds: impl Fn() -> bool) {
    wait_within(WAIT, holds).await;
}

async fn wait_within(within: Duration, holds: impl Fn() -> bool) {
    timeout(within, async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("it didn't come to hold within {within:?}"));
}

async fn start_session(home: &Scratch, alice: &mut Link) {
    let folder = home.path().join("api");
    std::fs::create_dir_all(&folder).unwrap();
    let cwd = Some(folder.display().to_string());
    let command = Some(vec!["cat".to_string()]);
    alice
        .send(
            0,
            ClientMsg::Create { id: 1, name: None, command, cwd, cols: 80, rows: 24, keep: None, conversation: None },
        )
        .await;
    assert!(matches!(alice.answer(1).await, ServerMsg::Created { .. }));
}

/// One connection to the daemon.
struct Link {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// What came while something else was waited for.
    told: VecDeque<(u16, ServerMsg)>,
}

impl Link {
    /// `admission`'s connection; the machine's own socket with none.
    async fn connect(d: &Arc<Daemon>, admission: Option<crate::Admission>) -> Link {
        Link::connect_buffered(d, admission, 1 << 20).await
    }

    /// As [`Link::connect`], with at most `buffer` bytes on the way to it.
    async fn connect_buffered(d: &Arc<Daemon>, admission: Option<crate::Admission>, buffer: usize) -> Link {
        let (ours, theirs) = tokio::io::duplex(buffer);
        let (r, w) = tokio::io::split(theirs);
        match admission {
            Some(a) => drop(tokio::spawn(d.clone().serve_admitted(r, w, a))),
            None => drop(tokio::spawn(d.clone().serve(r, w, crate::Grant::Machine))),
        }
        let (r, w) = tokio::io::split(ours);
        let mut link = Link { rd: proto::reader(r), wr: proto::writer(w), told: VecDeque::new() };
        let hello = Hello { version: proto::PROTOCOL_VERSION, name: "a test's".into() };
        proto::send_hello(&mut link.wr, &hello).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut link.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        link
    }

    async fn send(&mut self, channel: u16, msg: ClientMsg) {
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// As [`Link::send`], unless the daemon has closed the connection.
    async fn send_if_open(&mut self, channel: u16, msg: ClientMsg) {
        let _ = proto::send_on(&mut self.wr, channel, &msg).await;
    }

    /// The next message, credit granted for it; `None` once hung up.
    async fn read(&mut self) -> Option<(u16, ServerMsg)> {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("the daemon is quiet").ok()??;
        let (channel, msg) = proto::decode_server_on(&frame, proto::PROTOCOL_VERSION).unwrap();
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            let _ = proto::send_on(&mut self.wr, channel, &credit).await;
        }
        Some((channel, msg))
    }

    async fn answer(&mut self, id: u64) -> ServerMsg {
        self.answer_on(id).await.1
    }

    /// The answer to request `id`, and the channel it came on.
    async fn answer_on(&mut self, id: u64) -> (u16, ServerMsg) {
        loop {
            let (channel, msg) = self.read().await.expect("the daemon hung up");
            if msg.id() == Some(id) {
                return (channel, msg);
            }
            self.told.push_back((channel, msg));
        }
    }

    /// Attaches to `api/1`: the channel.
    async fn attach(&mut self) -> u16 {
        self.send(0, ClientMsg::Attach { id: 2, terminal: "api/1".into(), cols: 80, rows: 24 }).await;
        loop {
            let (channel, msg) = self.read().await.expect("the daemon hung up");
            if let ServerMsg::Attached { id: 2, .. } = msg {
                return channel;
            }
            self.told.push_back((channel, msg));
        }
    }

    /// Reads until the output on `channel` holds `text`.
    async fn output_until(&mut self, channel: u16, text: &str) {
        let mut output = String::new();
        while !output.contains(text) {
            if let Some((on, ServerMsg::Output(bytes))) = self.read().await
                && on == channel
            {
                output.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    /// The output on `channel` for `within`.
    async fn output_within(&mut self, channel: u16, within: Duration) -> String {
        let mut output = String::new();
        let _ = timeout(within, async {
            while let Some((on, msg)) = self.read().await {
                if let (true, ServerMsg::Output(bytes)) = (on == channel, msg) {
                    output.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
        })
        .await;
        output
    }

    /// Everything it is told until the daemon hangs up.
    async fn until_hung_up(&mut self) -> Vec<(u16, ServerMsg)> {
        let mut told: Vec<(u16, ServerMsg)> = self.told.drain(..).collect();
        while let Some(next) = self.read().await {
            told.push(next);
        }
        told
    }
}
