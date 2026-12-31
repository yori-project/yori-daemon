//! Sessions and terminals in protocol major 1, served by the one loop
//! legacy is served by: a client starts, lists, attaches, types and asks
//! the daemon's status and its build (`build`); a value out of range
//! refuses that message alone; a key removed from the trust store loses
//! its grant at once and is told why, as in legacy; a client that closes
//! its side gets every answer; and members are refused as in legacy
//! (`roles`); a session's layout,
//! the pins and the private move (`structure`); a terminal's history
//! before attaching (`history`) and each session's history
//! (`session_history`); exec, files and put (`files`), and
//! what `file-ops` adds to them (`file_ops`); what an agent
//! asks, updates and leaving a session for good (`orchestration`); who
//! is told the files not read (`files_not_read`), nothing at a path a
//! listing or a read named, told as a value (`not_there`), and forwards
//! between two daemons (`forwards`). Every home a scratch one.

use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt as _, DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, version};
use yori_net::DeviceKey;
use yori_proto::m1::{self, Told};
use yori_proto::major::SPOKEN_AFTER_LEGACY;
use yori_proto::settle::answer::{Answer, Heard, read_answer};
use yori_proto::settle::preamble::encode_preamble;
use yori_proto::{
    self as proto, ClientMsg, FileLeftAlone, FileSetAside, Greeting, Hello, LeftAlone, PROTOCOL_VERSION, Role,
    ServerMsg, capability,
};

mod access;
mod access_members;
mod build;
mod checked_end;
mod file_ops;
mod files;
mod files_not_read;
mod forwards;
mod history;
mod input_mode;
mod not_there;
mod orchestration;
mod pairing;
mod roles;
mod sandbox;
mod session_history;
mod setup;
mod structure;
mod usage_id;

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX`, deleted on drop.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn daemon_in(home: &Scratch) -> Arc<Daemon> {
    let mut config = Config::new(Some(home.0.clone()), None, version::info("major-one"), Launch::InProcess, Vec::new());
    config.any_port = true;
    Daemon::start(config).await.unwrap()
}

/// A connection in major 1, said hello on.
struct One {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
    welcome: m1::Welcome,
}

/// How a connection the test makes is let in.
enum LetIn {
    /// With this grant, on this machine's socket.
    Granted(Grant),
    /// As a transport that proved a key does.
    Admitted(Admission),
}

impl One {
    /// On this machine's socket, as its owner.
    async fn owner(daemon: &Arc<Daemon>) -> One {
        One::let_in(daemon, LetIn::Granted(Grant::Machine), 1 << 20).await
    }

    /// Given `role` in the session `session` (its id) on this machine's
    /// socket, and in it (`Join`): it is shared from then on.
    async fn member(daemon: &Arc<Daemon>, session: u64, role: Role) -> One {
        let mut member = One::let_in(daemon, LetIn::Granted(Grant::sessions([(session, role)])), 1 << 20).await;
        let session = yori_proto::id_address(session);
        let joined = member.ask(|id| ClientMsg::Join { id, session }).await;
        assert!(matches!(joined, ServerMsg::Joined { .. }), "{joined:?}");
        member
    }

    /// Let in as `let_in` says, its major settled by the preamble, with at
    /// most `buffer` bytes in flight from the daemon while this client
    /// isn't reading.
    async fn let_in(daemon: &Arc<Daemon>, let_in: LetIn, buffer: usize) -> One {
        One::let_in_listing(daemon, let_in, buffer, &[capability::SESSIONS]).await
    }

    /// As [`One::let_in`], its hello listing `capabilities`.
    async fn let_in_listing(daemon: &Arc<Daemon>, let_in: LetIn, buffer: usize, capabilities: &[&str]) -> One {
        let capabilities = capabilities.iter().map(|c| c.to_string()).collect();
        One::greeted(daemon, let_in, buffer, m1::Hello { name: "kai".into(), capabilities }).await
    }

    /// As [`One::let_in`], saying `hello`.
    async fn greeted(daemon: &Arc<Daemon>, let_in: LetIn, buffer: usize, hello: m1::Hello) -> One {
        let (ours, theirs) = tokio::io::duplex(buffer);
        let (r, w) = tokio::io::split(theirs);
        match let_in {
            LetIn::Admitted(admission) => drop(tokio::spawn(daemon.clone().serve_admitted(r, w, admission))),
            LetIn::Granted(grant) => drop(tokio::spawn(daemon.clone().serve(r, w, grant))),
        }
        let (mut r, mut w) = tokio::io::split(ours);
        w.write_all(&encode_preamble(SPOKEN_AFTER_LEGACY)).await.unwrap();
        let heard = timeout(WAIT, read_answer(&mut r)).await.unwrap().unwrap();
        assert_eq!(heard, Heard::Answer(Answer::Chosen(1)));
        let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
        proto::send_frame(&mut wr, Bytes::from(m1::encode_hello(&hello))).await.unwrap();
        let frame = timeout(WAIT, proto::recv_frame(&mut rd)).await.unwrap().unwrap().expect("a greeting");
        let m1::Greeting::Welcome(welcome) = m1::decode_greeting(&frame).unwrap() else { panic!("not welcomed") };
        One { rd, wr, next: 0, welcome }
    }

    /// Send `msg` on `channel`.
    async fn send(&mut self, channel: u16, msg: &ClientMsg) {
        let frame = m1::encode_client(channel, msg).expect("major 1 carries it");
        proto::send_frame(&mut self.wr, Bytes::from(frame)).await.unwrap();
    }

    /// Ask on channel 0: the answer, what came before it passed over.
    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        self.next += 1;
        let id = self.next;
        self.send(0, &msg(id)).await;
        loop {
            if let (0, msg) = self.told().await
                && msg.id() == Some(id)
            {
                return msg;
            }
        }
    }

    /// The next message, on its channel.
    async fn told(&mut self) -> (u16, ServerMsg) {
        match self.next_told().await {
            Told::Message { channel, msg } => (channel, msg),
            other => panic!("expected a message, got {other:?}"),
        }
    }

    async fn next_told(&mut self) -> Told {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.unwrap().unwrap().expect("hung up");
        m1::decode_told(&frame).unwrap()
    }

    /// Everything said on `channel` until `until` holds of a message.
    async fn until_on(&mut self, channel: u16, until: impl Fn(&ServerMsg) -> bool) {
        loop {
            let (on, msg) = self.told().await;
            if on == channel && until(&msg) {
                return;
            }
        }
    }
}

#[tokio::test]
async fn sessions_and_terminals_are_served_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    assert_eq!(kai.welcome.role, Role::Owner);
    let listed = kai.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(&listed, ServerMsg::Snapshot { sessions, .. } if sessions.is_empty()), "{listed:?}");

    let create = |id| ClientMsg::Create {
        id,
        name: Some("api".into()),
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal, .. } = kai.ask(create).await else { panic!("not created") };

    // Asked on channel 0, it opens a channel of its own.
    kai.send(0, &ClientMsg::Attach { id: 0, terminal: terminal.clone(), cols: 80, rows: 24 }).await;
    let channel = loop {
        if let (channel, ServerMsg::Attached { terminal_id, .. }) = kai.told().await {
            assert!(terminal_id.is_some());
            break channel;
        }
    };
    kai.send(channel, &ClientMsg::Input(b"from-major-1\r".to_vec().into())).await;
    let typed =
        |m: &ServerMsg| matches!(m, ServerMsg::Output(bytes) if bytes.windows(12).any(|w| w == b"from-major-1"));
    kai.until_on(channel, typed).await;

    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    let said = version::info("major-one");
    assert_eq!(status.build.release, said.version.split('+').next().unwrap(), "its release alone");
    assert_eq!(status.build.build, said.build);
    assert!(status.left_alone.is_empty(), "{:?}", status.left_alone);

    let session = terminal.split('/').next().unwrap().to_string();
    let ended = kai.ask(|id| ClientMsg::KillAll { id, session }).await;
    assert!(matches!(ended, ServerMsg::Done { .. }), "{ended:?}");
}

#[tokio::test]
async fn a_value_out_of_range_refuses_that_message_alone() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    // `Attach` (case 15) on channel 1, id 5, of terminal "x" at 70000
    // columns: no terminal is that wide.
    let attach = [0x0a, 1, b'x', 0x10, 0xf0, 0xa2, 0x04, 0x18, 24];
    let mut frame = vec![0x08, 1, 0x10, 5, 0x7a, attach.len() as u8];
    frame.extend(attach);
    proto::send_frame(&mut kai.wr, Bytes::from(frame)).await.unwrap();
    // Past the news an owner is told as it connects.
    let told = loop {
        match kai.next_told().await {
            Told::Message { .. } => continue,
            other => break other,
        }
    };
    let Told::Refused(refusal) = told else { panic!("not refused: {told:?}") };
    assert_eq!(refusal.id, 5);
    assert!(refusal.why.contains("cols") && refusal.why.contains("70000"), "{}", refusal.why);
    // The connection carries on.
    assert!(matches!(kai.ask(|id| ClientMsg::Status { id }).await, ServerMsg::Status { .. }));
}

#[tokio::test]
async fn a_key_removed_from_the_trust_store_loses_its_grant_in_major_1_at_once() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let laptop = DeviceKey::generate().unwrap();
    let mut alice = Legacy::owner(&daemon).await;
    let trusted =
        alice.ask(|id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");

    let mut far = One::let_in(&daemon, LetIn::Admitted(daemon.admit(&laptop.public()).unwrap()), 1 << 20).await;
    assert_eq!(far.welcome.role, Role::Owner, "a trusted device");
    assert!(matches!(far.ask(|id| ClientMsg::Status { id }).await, ServerMsg::Status { .. }));

    let untrust = alice.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    assert!(matches!(untrust, ServerMsg::Untrusted { .. }), "{untrust:?}");
    // Hung up on, told why last: nothing more is served to it.
    let ended = async {
        let mut last = None;
        while let Ok(Some(frame)) = proto::recv_frame(&mut far.rd).await {
            last = Some(m1::decode_told(&frame).unwrap());
        }
        last
    };
    let last = timeout(WAIT, ended).await.expect("still served after its key was removed");
    let Some(Told::Message { channel: 0, msg: ServerMsg::LetInNoMore { why } }) = last else {
        panic!("not told why it was hung up on: {last:?}")
    };
    assert!(why.contains("no longer trusts your key"), "{why}");
}

/// A client that sends what the daemon answers by itself (a request of a
/// kind it doesn't know) and closes its side at once still gets every
/// answer, before the connection ends, though it reads none until then
/// and the answers wait for room.
#[tokio::test]
async fn a_client_that_closes_its_side_still_gets_every_answer_to_what_it_sent() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::let_in(&daemon, LetIn::Granted(Grant::Machine), 64).await;
    const ASKED: u64 = 100;
    for id in 1..=ASKED {
        // `id`, then field 900 (empty), a kind of request no release has.
        let unknown = [&[0x10, id as u8][..], &[0xa2, 0x38, 0]].concat();
        proto::send_frame(&mut kai.wr, Bytes::from(unknown)).await.unwrap();
    }
    kai.wr.get_mut().shutdown().await.unwrap();
    let answered = async {
        let mut ids = Vec::new();
        while let Ok(Some(frame)) = proto::recv_frame(&mut kai.rd).await {
            if let Told::Unsupported(unsupported) = m1::decode_told(&frame).unwrap() {
                ids.push(unsupported.id);
            }
        }
        ids
    };
    let ids = timeout(WAIT, answered).await.expect("the connection never ended");
    assert_eq!(ids, (1..=ASKED).collect::<Vec<_>>(), "every answer, in order, before the end");
}

/// A connection in legacy.
struct Legacy {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
}

impl Legacy {
    /// On this machine's socket, as its owner.
    async fn owner(daemon: &Arc<Daemon>) -> Legacy {
        Legacy::granted(daemon, Grant::Machine).await
    }

    /// On this machine's socket, with `grant`.
    async fn granted(daemon: &Arc<Daemon>, grant: Grant) -> Legacy {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve(r, w, grant)));
        let (r, w) = tokio::io::split(ours);
        let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
        proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "alice".into() }).await.unwrap();
        let greeting = timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap().unwrap();
        assert!(matches!(greeting, Some(Greeting::Welcome(_))), "{greeting:?}");
        Legacy { rd, wr, next: 0 }
    }

    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        self.next += 1;
        let id = self.next;
        proto::send_on(&mut self.wr, 0, &msg(id)).await.unwrap();
        loop {
            if let (0, m) = self.next().await
                && m.id() == Some(id)
            {
                return m;
            }
        }
    }

    /// The next message, on its channel.
    async fn next(&mut self) -> (u16, ServerMsg) {
        timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd)).await.unwrap().unwrap().expect("hung up")
    }
}

#[tokio::test]
async fn status_names_each_kind_of_file_left_alone_and_why_in_major_1() {
    let home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    // A later file major's sessions and structure files, last screen and
    // trust store. (A chat's are named as the chat relay reads them.)
    let newer = [99u32.to_be_bytes().as_slice(), &[0xff; 16]].concat();
    std::fs::write(yori_daemon::state::sessions_file(&home.0), &newer).unwrap();
    std::fs::write(home.0.join("state/structure.state"), &newer).unwrap();
    let screens = yori_daemon::state::screens_dir(&home.0);
    std::fs::create_dir_all(&screens).unwrap();
    std::fs::write(screens.join(format!("{:016x}.screen", 7)), &newer).unwrap();
    std::fs::write(home.0.join("trust.json"), r#"{"format": 99}"#).unwrap();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    let newer_major = |kind: &str| FileLeftAlone { kind: kind.into(), why: LeftAlone::NewerMajor(99) };
    let kinds = ["screen", "sessions", "structure", "trust"];
    assert_eq!(status.left_alone, kinds.map(newer_major));
}

/// A trust store this release can't read is named in the status with its
/// reason as a value, whichever it is: a newer format, or a required
/// feature this release lacks.
#[tokio::test]
async fn status_says_why_the_trust_store_is_left_alone_in_major_1() {
    let lacking = vec!["expiring-devices".to_string()];
    for (written, why) in [
        (r#"{"format": 2}"#, LeftAlone::NewerMajor(2)),
        (r#"{"format": 1, "required": ["expiring-devices"]}"#, LeftAlone::Lacks(lacking)),
    ] {
        let home = Scratch::new();
        std::fs::write(home.0.join("trust.json"), written).unwrap();
        let daemon = daemon_in(&home).await;
        let mut kai = One::owner(&daemon).await;
        let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
        assert_eq!(status.left_alone, [FileLeftAlone { kind: "trust".into(), why }], "{written}");
    }
}

/// A damaged sessions file is named in the status as set aside, with
/// where its copy went: its sessions ended as the daemon started.
#[tokio::test]
async fn status_names_a_damaged_sessions_file_set_aside_and_where_its_copy_went_in_major_1() {
    let home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    let sessions = yori_daemon::state::sessions_file(&home.0);
    // A body that is no message at all: a key whose varint never ends.
    let damaged = [yori_daemon::state::FILE_MAJOR.to_be_bytes().as_slice(), &[0xff]].concat();
    std::fs::write(&sessions, &damaged).unwrap();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    let [FileSetAside { kind, copy: Some(copy) }] = status.set_aside.as_slice() else { panic!("{status:?}") };
    assert_eq!(kind, "sessions");
    assert_eq!(std::fs::read(copy).unwrap(), damaged, "its copy is not the damaged file");
    assert!(copy.starts_with(&sessions.display().to_string()), "{copy}");
}

/// Every kind of file the daemon reads that it finds damaged as it starts
/// is named in the status as set aside, with where its copy went: its
/// state files, its trust store and its histories alike.
#[tokio::test]
async fn status_names_every_kind_of_damaged_file_set_aside_in_major_1() {
    let home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    // Bodies that are no message at all: a key whose varint never ends.
    let structure = home.0.join("state/structure.state");
    std::fs::write(&structure, [yori_daemon::structure::FORMAT.to_be_bytes().as_slice(), &[0xff]].concat()).unwrap();
    let terminals = yori_daemon::state::terminals_file(&home.0);
    std::fs::write(&terminals, [yori_daemon::state::FILE_MAJOR.to_be_bytes().as_slice(), &[0xff]].concat()).unwrap();
    std::fs::write(home.0.join("trust.json"), "{ not a trust store").unwrap();
    let histories = yori_daemon::history::dir(&home.0);
    std::fs::create_dir_all(&histories).unwrap();
    std::fs::write(histories.join(format!("{:016x}.log", 7)), "not a history").unwrap();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    let mut kinds: Vec<&str> = status.set_aside.iter().map(|file| file.kind.as_str()).collect();
    kinds.sort();
    assert_eq!(kinds, ["history", "structure", "terminals", "trust"], "{status:?}");
    for file in &status.set_aside {
        let copy = file.copy.as_deref().unwrap_or_else(|| panic!("{file:?} not moved"));
        assert!(std::path::Path::new(copy).exists(), "{file:?}: no copy there");
    }
}

/// A history file a later release wrote is named in the status as left as
/// it is, with its file major.
#[tokio::test]
async fn status_names_a_history_file_left_as_it_is_in_major_1() {
    let home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    let histories = yori_daemon::history::dir(&home.0);
    std::fs::create_dir_all(&histories).unwrap();
    let later = [b"yorihist".as_slice(), &99u32.to_be_bytes(), b"a later release's"].concat();
    std::fs::write(histories.join(format!("{:016x}.log", 7)), &later).unwrap();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    assert_eq!(status.left_alone, [FileLeftAlone { kind: "history".into(), why: LeftAlone::NewerMajor(99) }]);
}
